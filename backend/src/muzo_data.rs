//! Opt-in last-resort stream resolver for the hosted Muzo Data API.
//! Catalogue search stays in YouTube Music; its video ID is passed internally.
use futures_util::StreamExt;
use std::{collections::VecDeque, fmt, time::Duration};

use async_trait::async_trait;
use serde_json::Value;

use crate::{
    AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};

const API: &str = "https://data.kouzu.in";
const MAPPED_SOURCE_LIMIT: usize = 128;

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
    mapped_source_tracks: std::sync::Arc<std::sync::Mutex<VecDeque<Track>>>,
}

struct Secret(String);
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl MuzoDataProvider {
    /// Create an opt-in source resolver with the user's Muzo API key.
    pub fn new(key: impl Into<String>) -> Result<Self> {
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
            mapped_source_tracks: std::sync::Arc::new(std::sync::Mutex::new(VecDeque::new())),
        })
    }

    #[cfg(test)]
    fn with_test_api(key: &str, base: String) -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            api_base: base,
            key: std::sync::Arc::new(Secret(key.into())),
            mapped_source_tracks: std::sync::Arc::new(std::sync::Mutex::new(VecDeque::new())),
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

    fn remember_source_track(&self, track: &Track) {
        let mut tracks = self
            .mapped_source_tracks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        tracks.retain(|existing| existing.id != track.id);
        tracks.push_back(track.clone());
        while tracks.len() > MAPPED_SOURCE_LIMIT {
            tracks.pop_front();
        }
    }

    fn has_mapped_source_track(&self, track: &Track) -> bool {
        self.mapped_source_tracks
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .any(|mapped| mapped == track)
    }
}

#[async_trait]
impl Provider for MuzoDataProvider {
    fn id(&self) -> ProviderId {
        ProviderId::MuzoData
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: false,
            streaming: true,
            requires_authentication: true,
            requires_subscription: false,
            experimental: true,
        }
    }
    async fn search(&self, _query: &SearchQuery) -> Result<SearchResults> {
        Err(BackendError::Unavailable(
            "Muzo Data is a playback source; catalogue search uses YouTube Music".into(),
        ))
    }

    fn source_for_catalog_track(&self, catalog_track: &Track) -> Option<Track> {
        if catalog_track.provider != ProviderId::YouTubeMusic
            || !valid_video_id(&catalog_track.id)
            || catalog_track.title.trim().is_empty()
            || catalog_track.artists.is_empty()
            || catalog_track
                .artists
                .iter()
                .any(|artist| artist.trim().is_empty())
        {
            return None;
        }
        let source = Track {
            provider: self.id(),
            id: catalog_track.id.clone(),
            title: catalog_track.title.clone(),
            artists: catalog_track.artists.clone(),
            album: catalog_track.album.clone(),
            isrc: catalog_track.isrc.clone(),
            duration: catalog_track.duration,
            format: catalog_track.format.clone(),
            license_url: None,
        };
        self.remember_source_track(&source);
        Some(source)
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
        if !self.has_mapped_source_track(track) {
            return Err(BackendError::Provider(
                "Muzo Data source must come from a selected YouTube Music track".into(),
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
                "Muzo Data CDN path does not match the selected catalog track".into(),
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
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Body,
        extract::State,
        http::{HeaderMap, StatusCode},
        response::Response,
        routing::get,
    };
    use bytes::Bytes;
    use std::sync::Arc;

    #[derive(Clone)]
    struct Fixture {
        data: Bytes,
        key: String,
        status: StatusCode,
        base: String,
    }

    struct CatalogFixture {
        track: Track,
    }

    #[async_trait::async_trait]
    impl Provider for CatalogFixture {
        fn id(&self) -> ProviderId {
            ProviderId::YouTubeMusic
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                search: true,
                streaming: false,
                requires_authentication: false,
                requires_subscription: false,
                experimental: true,
            }
        }

        async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
            assert_eq!(query.text, "synthetic test recording");
            Ok(SearchResults {
                tracks: vec![self.track.clone()],
                ..SearchResults::default()
            })
        }

        async fn resolve(&self, _: &Track, _: AudioQuality) -> Result<StreamDescriptor> {
            Err(BackendError::Unavailable(
                "YouTube Music is catalogue-only in this fixture".into(),
            ))
        }
    }

    async fn resolve(State(state): State<Fixture>, headers: HeaderMap) -> Response {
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
        let data = Bytes::from_static(include_bytes!("../tests/fixtures/muzo-synthetic.flac"));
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
        let provider = MuzoDataProvider::with_test_api("local-secret-test", base);
        (provider, server, shutdown)
    }

    #[tokio::test]
    async fn youtube_search_source_match_and_flac_playback_work_end_to_end() {
        let (provider, server, shutdown) = fixture(StatusCode::OK).await;
        assert!(!provider.capabilities().search);
        let catalog_track = Track {
            provider: ProviderId::YouTubeMusic,
            id: "R-hYM3BqTbA".into(),
            title: "Synthetic test recording".into(),
            artists: vec!["Fixture Artist".into()],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: None,
        };
        let mut registry = crate::ProviderRegistry::new();
        registry.register(Arc::new(CatalogFixture {
            track: catalog_track.clone(),
        }));
        registry.register(Arc::new(provider.clone()));
        let report = registry
            .search(&SearchQuery::new("synthetic test recording"))
            .await;
        assert!(report.failures.is_empty());
        assert_eq!(
            report.results.tracks.as_slice(),
            std::slice::from_ref(&catalog_track)
        );
        assert!(
            report
                .results
                .tracks
                .iter()
                .all(|track| track.provider == ProviderId::YouTubeMusic)
        );
        let matches = registry.sources_for(&catalog_track).await;
        assert!(matches.failures.is_empty());
        assert_eq!(matches.sources.len(), 1);
        assert_eq!(matches.sources[0].provider, ProviderId::MuzoData);
        assert_eq!(matches.sources[0].id, catalog_track.id);
        let mut altered_source = matches.sources[0].clone();
        altered_source.title = "Different title".into();
        assert!(
            provider
                .resolve(&altered_source, AudioQuality::Lossless)
                .await
                .is_err()
        );
        let descriptor = registry
            .resolve_with_fallback(&catalog_track, &matches.sources, AudioQuality::Lossless)
            .await
            .unwrap();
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
            let source = provider
                .source_for_catalog_track(&Track {
                    provider: ProviderId::YouTubeMusic,
                    id: "R-hYM3BqTbA".into(),
                    title: "Song".into(),
                    artists: vec!["Artist".into()],
                    album: None,
                    isrc: None,
                    duration: None,
                    format: None,
                    license_url: None,
                })
                .unwrap();
            let error = provider
                .resolve(&source, AudioQuality::Lossless)
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected));
            assert!(!error.contains("local-secret-test"));
            let _ = shutdown.send(());
            server.await.unwrap();
        }
        let provider = MuzoDataProvider::new("a-secret-key").unwrap();
        assert!(provider.media_url("https://evil.example/audio").is_err());
        let track = Track {
            provider: ProviderId::MuzoData,
            id: "bad-id".into(),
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
                .contains("invalid Muzo Data catalog identity")
        );
        let unlinked_track = Track {
            id: "R-hYM3BqTbA".into(),
            ..track
        };
        assert!(
            provider
                .resolve(&unlinked_track, AudioQuality::Lossless)
                .await
                .unwrap_err()
                .to_string()
                .contains("selected YouTube Music track")
        );
        let descriptor = StreamDescriptor {
            url: "https://example.test/audio?token=secret-query".into(),
            headers: vec![
                ("Authorization".into(), "Bearer super-secret".into()),
                ("X-API-Key".into(), "api-secret".into()),
                ("X-Auth-Token".into(), "auth-token-secret".into()),
                ("X-Access-Token".into(), "access-token-secret".into()),
            ],
            format: None,
            advertised_quality: None,
            content_length_bytes: None,
        };
        let debug = format!("{descriptor:?}");
        assert!(
            !debug.contains("super-secret")
                && !debug.contains("api-secret")
                && !debug.contains("auth-token-secret")
                && !debug.contains("access-token-secret")
                && !debug.contains("secret-query")
        );
    }
}
