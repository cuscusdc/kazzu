//! Opt-in adapter for the hosted Muzo Data API. The API catalog is not a
//! rights registry: callers must supply the exact Muzo IDs they have licensed.
use futures_util::StreamExt;
use std::{collections::HashSet, fmt, time::Duration};

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};

const API: &str = "https://data.kouzu.in";
type AuthorizationPolicy = std::sync::Arc<dyn Fn(&Track) -> bool + Send + Sync>;

const CDN_HOSTS: [&str; 3] = [
    "broken-sunset-356a.veltrix620.workers.dev",
    "calm-bread-1e03.muzom4andlossless.workers.dev",
    "odd-frog-5512.antig9469.workers.dev",
];

/// Muzo Data API client. The key is only held in memory and is never formatted.
#[derive(Clone)]
pub struct MuzoDataProvider {
    client: reqwest::Client,
    api_base: String,
    key: std::sync::Arc<Secret>,
    authorized_ids: std::sync::Arc<HashSet<String>>,
    authorizer: Option<AuthorizationPolicy>,
}

struct Secret(String);
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl MuzoDataProvider {
    /// Create an explicitly opted-in adapter. `authorized_video_ids` must be
    /// populated by the integrator from its own licensing records.
    pub fn new(
        key: impl Into<String>,
        authorized_video_ids: impl IntoIterator<Item = String>,
    ) -> Result<Self> {
        let key = key.into();
        if key.trim().is_empty() {
            return Err(BackendError::AuthenticationRequired(
                "Muzo Data API key is empty".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            client,
            api_base: API.into(),
            key: std::sync::Arc::new(Secret(key)),
            authorized_ids: std::sync::Arc::new(authorized_video_ids.into_iter().collect()),
            authorizer: None,
        })
    }

    /// Construct with an application-owned per-recording authorization check.
    /// The callback should consult the integrator's rights and regional policy.
    pub fn with_authorization_policy(
        key: impl Into<String>,
        policy: impl Fn(&Track) -> bool + Send + Sync + 'static,
    ) -> Result<Self> {
        let mut provider = Self::new(key, std::iter::empty())?;
        provider.authorizer = Some(std::sync::Arc::new(policy));
        Ok(provider)
    }

    #[cfg(test)]
    fn with_test_api(key: &str, ids: impl IntoIterator<Item = String>, base: String) -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            api_base: base,
            key: std::sync::Arc::new(Secret(key.into())),
            authorized_ids: std::sync::Arc::new(ids.into_iter().collect()),
            authorizer: None,
        }
    }

    async fn get_json(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        let mut key_header = reqwest::header::HeaderValue::from_str(&self.key.0).map_err(|_| {
            BackendError::AuthenticationRequired("invalid configured Muzo API key".into())
        })?;
        key_header.set_sensitive(true);
        let response = self
            .client
            .get(format!("{}{path}", self.api_base))
            .query(params)
            .header("X-API-Key", key_header)
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(BackendError::AuthenticationRequired(
                "Muzo Data rejected the configured API key (401)".into(),
            ));
        }
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "Muzo Data daily request quota is exhausted (429)".into(),
            ));
        }
        if response.status().is_redirection() {
            return Err(BackendError::Provider(
                "Muzo Data API redirect refused".into(),
            ));
        }
        let response = response
            .error_for_status()
            .map_err(|error| BackendError::Network(error.without_url()))?;
        response
            .json()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))
    }

    fn media_url(&self, raw: &str) -> Result<reqwest::Url> {
        let url = reqwest::Url::parse(raw)
            .map_err(|_| BackendError::InvalidUrl("invalid Muzo Data media URL".into()))?;
        let test_loopback = cfg!(test)
            && url.scheme() == "http"
            && url
                .host_str()
                .is_some_and(|host| host == "127.0.0.1" || host == "localhost");
        if (!test_loopback && url.scheme() != "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || (!test_loopback && !url.port_or_known_default().is_some_and(|port| port == 443))
            || (!test_loopback && !url.host_str().is_some_and(|host| CDN_HOSTS.contains(&host)))
        {
            return Err(BackendError::InvalidUrl(
                "Muzo Data media URL host is not an explicitly trusted CDN".into(),
            ));
        }
        Ok(url)
    }

    async fn probe_flac(&self, url: &reqwest::Url) -> Result<AudioFormat> {
        let mut auth = reqwest::header::HeaderValue::from_str(&format!("Bearer {}", self.key.0))
            .map_err(|_| {
                BackendError::AuthenticationRequired("invalid configured Muzo API key".into())
            })?;
        auth.set_sensitive(true);
        let response = self
            .client
            .get(url.clone())
            .header(reqwest::header::AUTHORIZATION, auth)
            .header(reqwest::header::RANGE, "bytes=0-41")
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(BackendError::AuthenticationRequired(
                "Muzo Data CDN rejected the configured API key (401)".into(),
            ));
        }
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "Muzo Data CDN rate limited the request (429)".into(),
            ));
        }
        if response.status().is_redirection() {
            return Err(BackendError::Provider(
                "Muzo Data CDN redirect refused to protect credentials".into(),
            ));
        }
        let response = response.error_for_status()?;
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(BackendError::Provider(
                "Muzo Data CDN did not honor the bounded FLAC probe range".into(),
            ));
        }
        let content_range = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        if !content_range.starts_with("bytes 0-") {
            return Err(BackendError::Provider(
                "Muzo Data CDN returned an invalid FLAC probe range".into(),
            ));
        }
        if !response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().starts_with("audio/flac"))
        {
            return Err(BackendError::Provider(
                "Muzo Data CDN did not declare audio/flac".into(),
            ));
        }
        let mut body = response.bytes_stream();
        let mut prefix = Vec::with_capacity(42);
        while prefix.len() < 42 {
            let Some(chunk) = body.next().await else {
                break;
            };
            let chunk = chunk?;
            let take = (42 - prefix.len()).min(chunk.len());
            prefix.extend_from_slice(&chunk[..take]);
        }
        let bytes = prefix;
        if bytes.len() < 42
            || &bytes[..4] != b"fLaC"
            || bytes[4] & 0x7f != 0
            || bytes[5] != 0
            || bytes[6] != 0
            || bytes[7] != 34
        {
            return Err(BackendError::Provider(
                "Muzo Data lossless endpoint did not return a valid FLAC STREAMINFO header".into(),
            ));
        }
        let packed = u64::from_be_bytes(bytes[18..26].try_into().expect("fixed FLAC header"));
        let sample_rate_hz = ((packed >> 44) & 0x000f_ffff) as u32;
        let channels = ((packed >> 41) & 7) as u16 + 1;
        let bit_depth = ((packed >> 36) & 31) as u8 + 1;
        if sample_rate_hz == 0 || !matches!(bit_depth, 8 | 12 | 16 | 20 | 24 | 32) {
            return Err(BackendError::Provider(
                "FLAC STREAMINFO contains invalid format parameters".into(),
            ));
        }
        Ok(AudioFormat {
            codec: "flac".into(),
            sample_rate_hz: Some(sample_rate_hz),
            bit_depth: Some(bit_depth),
            channels: Some(channels),
            bitrate_kbps: None,
        })
    }
}

#[async_trait]
impl Provider for MuzoDataProvider {
    fn id(&self) -> ProviderId {
        ProviderId::MuzoData
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: !self.authorized_ids.is_empty() || self.authorizer.is_some(),
            requires_authentication: true,
            requires_subscription: false,
            experimental: true,
        }
    }
    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        let text = query.text.trim();
        if text.is_empty() || query.limit == 0 {
            return Ok(SearchResults::default());
        }
        let limit = query.limit.clamp(1, 50).to_string();
        let value = self
            .get_json(
                "/api/v1/ytm/search",
                &[("q", text), ("filter", "songs"), ("limit", &limit)],
            )
            .await?;
        let items = value
            .as_array()
            .or_else(|| value.get("items").and_then(Value::as_array))
            .or_else(|| value.get("results").and_then(Value::as_array))
            .or_else(|| value.get("tracks").and_then(Value::as_array))
            .or_else(|| {
                value.get("data").and_then(|d| {
                    d.as_array()
                        .or_else(|| d.get("items").and_then(Value::as_array))
                })
            })
            .cloned()
            .ok_or_else(|| {
                BackendError::Provider(
                    "Muzo Data search response did not match the documented item list shape".into(),
                )
            })?;
        let mut result = SearchResults::default();
        for item in items {
            if item
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| !kind.eq_ignore_ascii_case("song"))
            {
                continue;
            }
            let (Some(id), Some(title)) = (
                item.get("id").and_then(Value::as_str),
                item.get("title").and_then(Value::as_str),
            ) else {
                continue;
            };
            if !valid_video_id(id) {
                continue;
            }
            let artists = item
                .get("artists")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().or_else(|| a.get("name").and_then(Value::as_str)))
                .map(str::to_owned)
                .collect();
            result.tracks.push(Track {
                provider: ProviderId::MuzoData,
                id: id.into(),
                title: title.into(),
                artists,
                album: None,
                isrc: None,
                duration: None,
                format: None,
                license_url: None,
            });
            if result.tracks.len() >= query.limit.clamp(1, 50) {
                break;
            }
        }
        Ok(result)
    }
    async fn resolve(&self, track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != ProviderId::MuzoData {
            return Err(BackendError::Provider(
                "track belongs to another provider".into(),
            ));
        }
        if !valid_video_id(&track.id) {
            return Err(BackendError::Provider(
                "invalid Muzo Data catalog identity".into(),
            ));
        }
        if !self.authorized_ids.contains(&track.id)
            && !self.authorizer.as_ref().is_some_and(|policy| policy(track))
        {
            return Err(BackendError::AuthenticationRequired(
                "recording ID is not authorized by the integrator".into(),
            ));
        }
        let id = track.id.as_str();
        let value = self
            .get_json("/api/v1/stream/lossless", &[("id", id)])
            .await?;
        if value.get("id").and_then(Value::as_str) != Some(id) {
            return Err(BackendError::Provider(
                "Muzo Data resolver identity did not match the requested catalog ID".into(),
            ));
        }
        if !value
            .get("format")
            .and_then(Value::as_str)
            .is_some_and(|f| f.eq_ignore_ascii_case("flac"))
        {
            return Err(BackendError::Provider(
                "Muzo Data lossless resolver did not identify FLAC; refusing downgrade".into(),
            ));
        }
        let raw = value
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| BackendError::Provider("Muzo Data resolver omitted media URL".into()))?;
        let url = self.media_url(raw)?;
        if url.path().rsplit('/').next() != Some(id) {
            return Err(BackendError::InvalidUrl(
                "Muzo Data CDN path does not match the authorized catalog identity".into(),
            ));
        }
        let format = self.probe_flac(&url).await?;
        let content_length_bytes = value.get("contentLength").and_then(Value::as_u64);
        Ok(StreamDescriptor {
            url: url.to_string(),
            headers: vec![("Authorization".into(), format!("Bearer {}", self.key.0))],
            format: Some(format),
            advertised_quality: value
                .get("quality")
                .and_then(Value::as_str)
                .map(str::to_owned),
            content_length_bytes,
        })
    }
}

fn valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

impl fmt::Debug for MuzoDataProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MuzoDataProvider")
            .field("api_base", &self.api_base)
            .field("key", &self.key)
            .field("authorized_ids_count", &self.authorized_ids.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        extract::{Query, State},
        http::{HeaderMap, StatusCode},
        response::Response,
        routing::get,
    };
    use bytes::Bytes;
    use std::collections::HashMap;

    #[derive(Clone)]
    struct Fixture {
        data: Bytes,
        key: String,
        status: StatusCode,
        base: String,
    }

    async fn search(
        State(state): State<Fixture>,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        if state.status != StatusCode::OK {
            return Response::builder()
                .status(state.status)
                .body(Body::empty())
                .unwrap();
        }
        if headers.get("x-api-key").and_then(|v| v.to_str().ok()) != Some(state.key.as_str()) {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap();
        }
        if params.get("q").map(String::as_str) != Some("authorized fixture")
            || params.get("filter").map(String::as_str) != Some("songs")
        {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Body::empty())
                .unwrap();
        }
        Response::builder().header("content-type", "application/json").body(Body::from(r#"{"items":[{"type":"song","id":"R-hYM3BqTbA","title":"Authorized test recording","artists":[{"name":"Fixture Artist"}]},{"type":"album","id":"album_1","title":"Skip me"}]}"#)).unwrap()
    }
    async fn resolve(State(state): State<Fixture>, headers: HeaderMap) -> Response {
        if headers.get("x-api-key").and_then(|v| v.to_str().ok()) != Some(state.key.as_str()) {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap();
        }
        let url = format!("{}/muzo/cdn/flac/lossless/R-hYM3BqTbA", state.base);
        Response::builder().header("content-type", "application/json").body(Body::from(serde_json::json!({"id":"R-hYM3BqTbA","format":"flac","quality":"lossless_24bit","url":url}).to_string())).unwrap()
    }
    async fn media(State(state): State<Fixture>, headers: HeaderMap) -> Response {
        if headers.get("authorization").and_then(|v| v.to_str().ok())
            != Some(format!("Bearer {}", state.key).as_str())
        {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap();
        }
        let (start, end) = headers
            .get("range")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.strip_prefix("bytes="))
            .and_then(|s| {
                let (start, end) = s.split_once('-')?;
                Some((
                    start.parse::<usize>().ok()?,
                    if end.is_empty() {
                        state.data.len().saturating_sub(1)
                    } else {
                        end.parse::<usize>().ok()?
                    },
                ))
            })
            .unwrap_or((0, state.data.len().saturating_sub(1)));
        let start = start.min(state.data.len());
        let end = end.saturating_add(1).min(state.data.len()).max(start);
        let chunk = state.data.slice(start..end);
        Response::builder()
            .status(if headers.contains_key("range") {
                StatusCode::PARTIAL_CONTENT
            } else {
                StatusCode::OK
            })
            .header("content-length", chunk.len())
            .header("content-type", "audio/flac")
            .header(
                "content-range",
                format!(
                    "bytes {start}-{}/{total}",
                    state.data.len().saturating_sub(1),
                    total = state.data.len()
                ),
            )
            .body(Body::from(chunk))
            .unwrap()
    }

    async fn fixture(
        status: StatusCode,
    ) -> (
        MuzoDataProvider,
        tokio::task::JoinHandle<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let data = Bytes::from_static(include_bytes!("../tests/fixtures/muzo-authorized.flac"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let base = format!("http://{address}");
        let state = Fixture {
            data,
            key: "local-secret-test".into(),
            status,
            base: base.clone(),
        };
        let app = Router::new()
            .route("/api/v1/ytm/search", get(search))
            .route("/api/v1/stream/lossless", get(resolve))
            .route("/muzo/cdn/flac/lossless/{id}", get(media))
            .with_state(state);
        let (shutdown, rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await
                .unwrap();
        });
        let provider =
            MuzoDataProvider::with_test_api("local-secret-test", Vec::<String>::new(), base);
        (provider, server, shutdown)
    }

    #[tokio::test]
    async fn textual_search_resolve_flac_samples_to_eof_and_redacts_secret() {
        let (provider, server, shutdown) = fixture(StatusCode::OK).await;
        let results = provider
            .search(&SearchQuery::new("authorized fixture"))
            .await
            .unwrap();
        assert_eq!(results.tracks.len(), 1);
        assert_eq!(results.tracks[0].id, "R-hYM3BqTbA");
        assert!(
            provider
                .resolve(&results.tracks[0], AudioQuality::Lossless)
                .await
                .is_err(),
            "catalogue hit alone must not authorize playback"
        );
        let authorized = MuzoDataProvider::with_test_api(
            "local-secret-test",
            ["R-hYM3BqTbA".to_owned()],
            provider.api_base.clone(),
        );
        let descriptor = authorized
            .resolve(&results.tracks[0], AudioQuality::Lossless)
            .await;
        let descriptor = descriptor.unwrap();
        assert_eq!(descriptor.format.as_ref().unwrap().codec, "flac");
        assert_eq!(
            descriptor.format.as_ref().unwrap().sample_rate_hz,
            Some(44_100)
        );
        assert_eq!(descriptor.format.as_ref().unwrap().bit_depth, Some(16));
        let samples = tokio::task::spawn_blocking(move || {
            crate::decode_stream(&descriptor)
                .unwrap()
                .collect::<Vec<_>>()
        })
        .await
        .unwrap();
        assert_eq!(samples.len(), 8_820);
        assert!(samples.iter().any(|sample| sample.abs() > 0.1));
        assert!(!format!("{provider:?}").contains("local-secret-test"));
        let _ = shutdown.send(());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn maps_auth_and_quota_failures_and_never_follows_untrusted_urls() {
        for (status, expected) in [
            (StatusCode::UNAUTHORIZED, "401"),
            (StatusCode::TOO_MANY_REQUESTS, "429"),
        ] {
            let (provider, server, shutdown) = fixture(status).await;
            let error = provider
                .search(&SearchQuery::new("test"))
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected));
            assert!(!error.contains("local-secret-test"));
            let _ = shutdown.send(());
            server.await.unwrap();
        }
        let provider = MuzoDataProvider::new("a-secret-key", ["R-hYM3BqTbA".to_owned()]).unwrap();
        assert!(provider.media_url("https://evil.example/audio").is_err());
        let track = Track {
            provider: ProviderId::MuzoData,
            id: "dQw4w9WgXcQ".into(),
            title: "x".into(),
            artists: vec![],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: None,
        };
        assert!(
            provider
                .resolve(&track, AudioQuality::Lossless)
                .await
                .unwrap_err()
                .to_string()
                .contains("not authorized")
        );
        let descriptor = StreamDescriptor {
            url: "https://example.test/audio?token=secret-query".into(),
            headers: vec![
                ("Authorization".into(), "Bearer super-secret".into()),
                ("X-API-Key".into(), "api-secret".into()),
            ],
            format: None,
            advertised_quality: None,
            content_length_bytes: None,
        };
        let debug = format!("{descriptor:?}");
        assert!(
            !debug.contains("super-secret")
                && !debug.contains("api-secret")
                && !debug.contains("secret-query")
        );
    }
}
