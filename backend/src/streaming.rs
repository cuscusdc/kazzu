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
            .timeout(std::time::Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .build()?;
        Ok(Self {
            client,
            max_chunk_bytes: 256 * 1024,
        })
    }

    pub async fn open(&self, stream: &StreamDescriptor, offset: Option<u64>) -> Result<AudioBody> {
        let url = reqwest::Url::parse(&stream.url)
            .map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(BackendError::InvalidUrl("only HTTP(S) is supported".into()));
        }
        let mut request = self.client.get(url);
        for (name, value) in &stream.headers {
            let name = header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
            let value = header::HeaderValue::from_str(value)
                .map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
            request = request.header(name, value);
        }
        if let Some(offset) = offset {
            request = request.header(header::RANGE, format!("bytes={offset}-"));
        }
        let response = request.send().await?.error_for_status()?;
        if offset.is_some() && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(BackendError::Provider(
                "server did not honor byte-range seek".into(),
            ));
        }
        Ok(body(response, self.max_chunk_bytes))
    }
}

fn body(response: Response, max_chunk_bytes: usize) -> AudioBody {
    Box::pin(futures_util::stream::unfold(
        (response.bytes_stream(), max_chunk_bytes),
        |(mut stream, max)| async move {
            match futures_util::StreamExt::next(&mut stream).await {
                Some(Ok(bytes)) if bytes.len() <= max => Some((Ok(bytes), (stream, max))),
                Some(Ok(_)) => Some((
                    Err(BackendError::Provider(
                        "HTTP body chunk exceeded configured memory bound".into(),
                    )),
                    (stream, max),
                )),
                Some(Err(error)) => Some((Err(BackendError::Network(error)), (stream, max))),
                None => None,
            }
        },
    ))
}
