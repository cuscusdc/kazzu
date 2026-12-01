use bytes::Bytes;
use futures_util::Stream;
use reqwest::{Client, Response, header};

use crate::{BackendError, Result, StreamDescriptor};

pub type AudioBody = std::pin::Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>;

/// Reusable HTTP client. Audio bodies are exposed as a stream of chunks; the
/// full recording is never accumulated by this crate.
#[derive(Clone)]
pub struct StreamingClient {
    client: Client,
    no_redirect_client: Client,
    max_chunk_bytes: usize,
}

impl Default for StreamingClient {
    fn default() -> Self {
        Self::new().expect("HTTP client configuration is valid")
    }
}

impl StreamingClient {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .read_timeout(std::time::Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .build()?;
        let no_redirect_client = Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .read_timeout(std::time::Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            client,
            no_redirect_client,
            max_chunk_bytes: 256 * 1024,
        })
    }

    pub async fn open(&self, stream: &StreamDescriptor, offset: Option<u64>) -> Result<AudioBody> {
        let url = reqwest::Url::parse(&stream.url)
            .map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(BackendError::InvalidUrl("only HTTP(S) is supported".into()));
        }
        let credentialed = stream.headers.iter().any(|(name, _)| is_sensitive(name));
        let client = if credentialed {
            &self.no_redirect_client
        } else {
            &self.client
        };
        let mut request = client.get(url);
        for (name, value) in &stream.headers {
            let name = header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
            let mut value = header::HeaderValue::from_str(value)
                .map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
            if is_sensitive(name.as_str()) {
                value.set_sensitive(true);
            }
            request = request.header(name, value);
        }
        if let Some(offset) = offset {
            request = request.header(header::RANGE, format!("bytes={offset}-"));
        }
        let response = request.send().await.map_err(|error| {
            if credentialed {
                BackendError::Provider("credentialed stream request failed".into())
            } else {
                BackendError::Network(error.without_url())
            }
        })?;
        if credentialed && response.status().is_redirection() {
            return Err(BackendError::Provider(
                "credentialed stream redirect refused".into(),
            ));
        }
        let response = response.error_for_status().map_err(|error| {
            if credentialed {
                BackendError::Provider("credentialed stream returned an HTTP error".into())
            } else {
                BackendError::Network(error.without_url())
            }
        })?;
        if offset.is_some() && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(BackendError::Provider(
                "server did not honor byte-range seek".into(),
            ));
        }
        Ok(body(response, self.max_chunk_bytes))
    }
}

fn is_sensitive(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key"
    )
}

fn body(response: Response, max_chunk_bytes: usize) -> AudioBody {
    Box::pin(futures_util::stream::unfold(
        (
            response.bytes_stream(),
            Bytes::new(),
            max_chunk_bytes.max(1),
        ),
        |(mut stream, mut pending, max)| async move {
            loop {
                if !pending.is_empty() {
                    let count = pending.len().min(max);
                    let chunk = pending.slice(..count);
                    pending = pending.slice(count..);
                    return Some((Ok(chunk), (stream, pending, max)));
                }
                match futures_util::StreamExt::next(&mut stream).await {
                    Some(Ok(bytes)) => pending = bytes,
                    Some(Err(error)) => {
                        return Some((
                            Err(BackendError::Network(error.without_url())),
                            (stream, pending, max),
                        ));
                    }
                    None => return None,
                }
            }
        },
    ))
}
