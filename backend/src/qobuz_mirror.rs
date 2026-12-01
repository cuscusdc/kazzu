//! Opt-in client for a configured Qobuz-compatible mirror.
//! The endpoint and API key are always supplied by the integrator.
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{
    StatusCode, Url,
    header::{HeaderName, HeaderValue},
};
use serde::Deserialize;

use crate::{
    Album, Artist, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};

const MAX_JSON: usize = 1024 * 1024;
const FLAC_STREAMINFO_BYTES: usize = 42;

#[derive(Clone)]
pub struct QobuzMirrorProvider {
    client: reqwest::Client,
    base_url: Url,
    api_key: HeaderValue,
}

impl QobuzMirrorProvider {
    pub fn new(endpoint: impl AsRef<str>, api_key: impl Into<String>) -> Result<Self> {
        let base_url = validate_endpoint(endpoint.as_ref())?;
        let raw_key = api_key.into();
        if raw_key.trim().is_empty() {
            return Err(BackendError::Provider(
                "Qobuz mirror API key is invalid".into(),
            ));
        }
        let mut api_key = HeaderValue::from_str(&raw_key)
            .map_err(|_| BackendError::Provider("Qobuz mirror API key is invalid".into()))?;
        api_key.set_sensitive(true);
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            client,
            base_url,
            api_key,
        })
    }

    fn endpoint(&self, path: &str) -> Url {
        let mut url = self.base_url.clone();
        let root = url.path().trim_end_matches('/');
        url.set_path(&format!("{root}{path}"));
        url
    }

    async fn bounded_body(&self, response: reqwest::Response, max: usize) -> Result<Vec<u8>> {
        if response.content_length().is_some_and(|n| n > max as u64) {
            return Err(BackendError::Provider(
                "Qobuz mirror response exceeds the size limit".into(),
            ));
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| BackendError::Network(e.without_url()))?;
            if body.len().saturating_add(chunk.len()) > max {
                return Err(BackendError::Provider(
                    "Qobuz mirror response exceeds the size limit".into(),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    async fn search_terms(&self, title: &str, artist: &str, limit: usize) -> Result<SearchResults> {
        let response = self
            .client
            .get(self.endpoint("/api/search"))
            .header(HeaderName::from_static("x-api-key"), self.api_key.clone())
            .query(&[
                ("title", title),
                ("artist", artist),
                ("limit", &limit.to_string()),
            ])
            .send()
            .await
            .map_err(|e| BackendError::Network(e.without_url()))?;
        check_status(response.status())?;
        let bytes = self.bounded_body(response, MAX_JSON).await?;
        let reply: SearchReply = serde_json::from_slice(&bytes)
            .map_err(|_| BackendError::Provider("invalid Qobuz mirror search response".into()))?;
        let tracks = reply
            .results
            .into_iter()
            .take(limit)
            .filter_map(|r| {
                let id = r.track_id.trim().to_owned();
                if id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_digit())
                    || r.title.trim().is_empty()
                {
                    return None;
                }
                Some(Track {
                    provider: ProviderId::Qobuz,
                    id,
                    title: r.title,
                    artists: if r.artist.trim().is_empty() {
                        vec![]
                    } else {
                        vec![r.artist]
                    },
                    album: r.album.filter(|s| !s.trim().is_empty()),
                    isrc: r.isrc.filter(|s| !s.trim().is_empty()),
                    duration: (r.duration_ms > 0).then(|| Duration::from_millis(r.duration_ms)),
                    format: None,
                    license_url: None,
                })
            })
            .collect();
        Ok(SearchResults {
            tracks,
            albums: Vec::<Album>::new(),
            artists: Vec::<Artist>::new(),
        })
    }
}

fn validate_endpoint(value: &str) -> Result<Url> {
    let url = Url::parse(value.trim())
        .map_err(|_| BackendError::InvalidUrl("invalid Qobuz mirror endpoint".into()))?;
    let local_http = cfg!(test)
        && url.scheme() == "http"
        && url
            .host_str()
            .is_some_and(|h| matches!(h, "127.0.0.1" | "localhost" | "[::1]"));
    if (url.scheme() != "https" && !local_http)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(BackendError::InvalidUrl("Qobuz mirror must be a caller-selected HTTPS endpoint without credentials, query, or fragment".into()));
    }
    Ok(url)
}

fn check_status(status: StatusCode) -> Result<()> {
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(BackendError::AuthenticationRequired(
            "Qobuz mirror rejected the configured API key".into(),
        ));
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(BackendError::RateLimited(
            "Qobuz mirror rate limited the request".into(),
        ));
    }
    if status != StatusCode::OK {
        return Err(BackendError::Provider(format!(
            "Qobuz mirror returned HTTP {status}"
        )));
    }
    Ok(())
}

#[derive(Deserialize)]
struct SearchReply {
    #[serde(default)]
    results: Vec<SearchItem>,
}
#[derive(Deserialize)]
struct SearchItem {
    track_id: String,
    title: String,
    #[serde(default)]
    artist: String,
    album: Option<String>,
    #[serde(default)]
    duration_ms: u64,
    isrc: Option<String>,
}

#[async_trait]
impl Provider for QobuzMirrorProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Qobuz
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: true,
            requires_authentication: true,
            requires_subscription: true,
            experimental: true,
        }
    }
    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        let text = query.text.trim();
        let limit = query.limit.min(50);
        if text.is_empty() || limit == 0 {
            return Ok(SearchResults::default());
        }
        self.search_terms(text, "", limit).await
    }
    async fn search_for_recording(
        &self,
        track: &Track,
        query: &SearchQuery,
    ) -> Result<SearchResults> {
        let title = if track.title.trim().is_empty() {
            query.text.trim()
        } else {
            track.title.trim()
        };
        let artist = track
            .artists
            .first()
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let limit = query.limit.min(50);
        if title.is_empty() || limit == 0 {
            return Ok(SearchResults::default());
        }
        self.search_terms(title, artist, limit).await
    }
    async fn resolve(&self, track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != ProviderId::Qobuz
            || track.id.trim().is_empty()
            || !track.id.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(BackendError::Provider(
                "Qobuz resolution requires a numeric Qobuz mirror track ID".into(),
            ));
        }
        let url = self.endpoint(&format!("/api/stream/{}", track.id));
        let response = self
            .client
            .get(url.clone())
            .header(HeaderName::from_static("x-api-key"), self.api_key.clone())
            .header(reqwest::header::RANGE, "bytes=0-41")
            .send()
            .await
            .map_err(|e| BackendError::Network(e.without_url()))?;
        if response.status() != StatusCode::OK && response.status() != StatusCode::PARTIAL_CONTENT {
            check_status(response.status())?;
        }
        let status = response.status();
        let mut content_length = response.content_length();
        if status == StatusCode::PARTIAL_CONTENT {
            let range = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let parts = range
                .strip_prefix("bytes 0-")
                .and_then(|v| v.split_once('/'));
            let total = parts
                .and_then(|(end, total)| {
                    (end.parse::<u64>() == Ok(41))
                        .then(|| total.parse::<u64>().ok())
                        .flatten()
                })
                .filter(|n| *n > 41)
                .ok_or_else(|| {
                    BackendError::Unavailable(
                        "Qobuz mirror returned an invalid or preview range".into(),
                    )
                })?;
            content_length = Some(total);
        }
        let mut bytes = Vec::with_capacity(FLAC_STREAMINFO_BYTES);
        let mut stream = response.bytes_stream();
        while bytes.len() < FLAC_STREAMINFO_BYTES {
            let Some(chunk) = stream.next().await else {
                break;
            };
            let chunk = chunk.map_err(|e| BackendError::Network(e.without_url()))?;
            let take = (FLAC_STREAMINFO_BYTES - bytes.len()).min(chunk.len());
            bytes.extend_from_slice(&chunk[..take]);
        }
        drop(stream);
        let (format, frames) = crate::flac::stream_info(&bytes)?;
        let rate = format.sample_rate_hz.filter(|r| *r > 0).ok_or_else(|| {
            BackendError::Unavailable("Qobuz stream has unknown sample rate".into())
        })?;
        if frames == 0 {
            return Err(BackendError::Unavailable(
                "Qobuz stream has unknown sample count".into(),
            ));
        }
        let actual_ms = (frames as u128).saturating_mul(1000) / u128::from(rate);
        let expected_duration = track.duration.ok_or_else(|| {
            BackendError::Unavailable(
                "selected recording has no known duration for stream validation".into(),
            )
        })?;
        if actual_ms.abs_diff(expected_duration.as_millis()) > 2000 {
            return Err(BackendError::Unavailable(
                "Qobuz mirror stream duration does not match the selected recording".into(),
            ));
        }
        let headers = vec![(
            "X-API-Key".into(),
            self.api_key
                .to_str()
                .expect("validated header value")
                .to_owned(),
        )];
        Ok(StreamDescriptor {
            url: url.to_string(),
            headers,
            format: Some(format),
            advertised_quality: Some("FLAC".into()),
            content_length_bytes: content_length,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        http::{HeaderMap, HeaderValue},
        routing::get,
    };

    async fn search(headers: HeaderMap) -> (HeaderMap, &'static str) {
        assert_eq!(
            headers.get("x-api-key").and_then(|v| v.to_str().ok()),
            Some("test-only-secret")
        );
        (
            HeaderMap::new(),
            r#"{"results":[{"track_id":"123","title":"Song","artist":"Artist","album":"Record","duration_ms":1000,"isrc":"USAAA0000001"},{"track_id":"12x","title":"bad"}]}"#,
        )
    }
    async fn stream(headers: HeaderMap) -> axum::response::Response {
        assert_eq!(
            headers.get("x-api-key").and_then(|v| v.to_str().ok()),
            Some("test-only-secret")
        );
        assert_eq!(
            headers.get("range").and_then(|v| v.to_str().ok()),
            Some("bytes=0-41")
        );
        let mut flac = vec![0u8; 42];
        flac[..4].copy_from_slice(b"fLaC");
        flac[4] = 0x80;
        flac[5..8].copy_from_slice(&[0, 0, 34]);
        flac[8..10].copy_from_slice(&16u16.to_be_bytes());
        flac[10..12].copy_from_slice(&4096u16.to_be_bytes());
        let packed = (44_100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 44_100;
        flac[18..26].copy_from_slice(&packed.to_be_bytes());
        let mut response = axum::response::Response::new(Body::from(flac));
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        response.headers_mut().insert(
            "content-range",
            HeaderValue::from_static("bytes 0-41/44142"),
        );
        response
            .headers_mut()
            .insert("content-length", HeaderValue::from_static("42"));
        response
    }
    async fn full_stream(headers: HeaderMap) -> axum::response::Response {
        assert_eq!(
            headers.get("x-api-key").and_then(|v| v.to_str().ok()),
            Some("test-only-secret")
        );
        assert_eq!(
            headers.get("range").and_then(|v| v.to_str().ok()),
            Some("bytes=0-41")
        );
        let mut flac = vec![0u8; 2 * 1024 * 1024];
        flac[..4].copy_from_slice(b"fLaC");
        flac[4] = 0x80;
        flac[5..8].copy_from_slice(&[0, 0, 34]);
        flac[8..10].copy_from_slice(&16u16.to_be_bytes());
        flac[10..12].copy_from_slice(&4096u16.to_be_bytes());
        let packed = (44_100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 44_100;
        flac[18..26].copy_from_slice(&packed.to_be_bytes());
        axum::response::Response::new(Body::from(flac))
    }
    async fn malformed_range() -> axum::response::Response {
        let mut response = axum::response::Response::new(Body::from(vec![0u8; 42]));
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        response
            .headers_mut()
            .insert("content-range", HeaderValue::from_static("bytes 0-40/41"));
        response
    }
    async fn redirect() -> axum::response::Response {
        let mut response = axum::response::Response::new(Body::empty());
        *response.status_mut() = StatusCode::FOUND;
        response.headers_mut().insert(
            "location",
            HeaderValue::from_static("https://example.invalid/"),
        );
        response
    }

    #[tokio::test]
    async fn searches_with_title_artist_and_maps_schema_and_validates_range_stream() {
        let app = Router::new()
            .route("/api/search", get(search))
            .route("/api/stream/123", get(stream));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let provider =
            QobuzMirrorProvider::new(format!("http://{address}"), "test-only-secret").unwrap();
        let recording = Track {
            provider: ProviderId::YouTubeMusic,
            id: "origin".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: None,
            isrc: None,
            duration: Some(Duration::from_secs(1)),
            format: None,
            license_url: None,
        };
        let found = provider
            .search_for_recording(
                &recording,
                &SearchQuery {
                    text: "ignored".into(),
                    limit: 5,
                },
            )
            .await
            .unwrap();
        assert_eq!(found.tracks.len(), 1);
        assert_eq!(found.tracks[0].provider, ProviderId::Qobuz);
        assert_eq!(found.tracks[0].isrc.as_deref(), Some("USAAA0000001"));
        let descriptor = provider
            .resolve(&found.tracks[0], AudioQuality::Lossless)
            .await
            .unwrap();
        assert_eq!(descriptor.format.unwrap().codec, "flac");
        assert_eq!(descriptor.content_length_bytes, Some(44_142));
    }

    #[tokio::test]
    async fn accepts_large_200_by_reading_only_prefix_and_rejects_duration_mismatch_or_missing_duration()
     {
        let app = Router::new().route("/api/stream/123", get(full_stream));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let provider =
            QobuzMirrorProvider::new(format!("http://{address}"), "test-only-secret").unwrap();
        let mut track = Track {
            provider: ProviderId::Qobuz,
            id: "123".into(),
            title: "Song".into(),
            artists: vec![],
            album: None,
            isrc: None,
            duration: Some(Duration::from_secs(1)),
            format: None,
            license_url: None,
        };
        assert!(
            provider
                .resolve(&track, AudioQuality::Lossless)
                .await
                .is_ok()
        );
        track.duration = Some(Duration::from_secs(30));
        assert!(
            provider
                .resolve(&track, AudioQuality::Lossless)
                .await
                .is_err()
        );
        track.duration = None;
        assert!(
            provider
                .resolve(&track, AudioQuality::Lossless)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn rejects_redirect_and_malformed_partial_range_without_following_redirect() {
        let app = Router::new()
            .route("/api/stream/456", get(redirect))
            .route("/api/stream/457", get(malformed_range));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let provider =
            QobuzMirrorProvider::new(format!("http://{address}"), "test-only-secret").unwrap();
        let track = |id: &str| Track {
            provider: ProviderId::Qobuz,
            id: id.into(),
            title: "Song".into(),
            artists: vec![],
            album: None,
            isrc: None,
            duration: Some(Duration::from_secs(1)),
            format: None,
            license_url: None,
        };
        assert!(
            provider
                .resolve(&track("456"), AudioQuality::Lossless)
                .await
                .is_err()
        );
        assert!(
            provider
                .resolve(&track("457"), AudioQuality::Lossless)
                .await
                .is_err()
        );
        assert!(provider.api_key.is_sensitive());
    }

    #[test]
    fn requires_explicit_https_endpoint_and_nonempty_key() {
        assert!(QobuzMirrorProvider::new("http://example.invalid", "key").is_err());
        assert!(QobuzMirrorProvider::new("https://example.invalid", " ").is_err());
        assert!(QobuzMirrorProvider::new("https://user:pass@example.invalid", "key").is_err());
        assert!(matches!(
            check_status(StatusCode::TOO_MANY_REQUESTS),
            Err(BackendError::RateLimited(_))
        ));
    }
}
