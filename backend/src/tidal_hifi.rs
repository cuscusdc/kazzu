//! Opt-in adapter for a self-hosted `binimum/hifi-api` compatible TIDAL
//! gateway. No public gateway is selected by default. Search is intended for
//! matching a YouTube Music catalogue result to a TIDAL source; callers should
//! pass title/artist/album text, never ask users for a TIDAL id.
//!
//! Playback currently accepts only full, unencrypted FLAC BTS manifests. It
//! deliberately rejects DASH/segmented and encrypted manifests because this
//! backend's HTTP streaming path cannot preserve those contracts safely yet.

use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{StatusCode, Url};
use serde::Deserialize;

use crate::{
    Album, Artist, AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities,
    ProviderId, Result, SearchQuery, SearchResults, StreamDescriptor, Track,
};

#[derive(Clone)]
pub struct TidalHifiProvider {
    client: reqwest::Client,
    base_url: Url,
}

impl TidalHifiProvider {
    /// Configure the base URL of an explicitly chosen `binimum/hifi-api`
    /// compatible server, for example `https://tidal-gateway.example`.
    /// There is intentionally no hard-coded third-party server.
    pub fn new(base_url: impl AsRef<str>) -> Result<Self> {
        let base_url = validate_base_url(base_url.as_ref())?;
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { client, base_url })
    }

    fn endpoint(&self, path: &str) -> Url {
        let mut url = self.base_url.clone();
        url.set_path(path);
        url
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<T> {
        let response = self
            .client
            .get(self.endpoint(path))
            .query(params)
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "TIDAL gateway rate limited the request (HTTP 429)".into(),
            ));
        }
        if matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            return Err(BackendError::AuthenticationRequired(
                "TIDAL gateway rejected the configured account/session".into(),
            ));
        }
        let status = response.status();
        if !status.is_success() {
            return Err(BackendError::Provider(format!(
                "TIDAL gateway returned HTTP {status}"
            )));
        }
        response.json().await.map_err(|error| {
            BackendError::Provider(format!(
                "invalid TIDAL gateway response: {}",
                error.without_url()
            ))
        })
    }

    async fn search_tracks(&self, text: &str, limit: usize) -> Result<Vec<Track>> {
        let reply: ApiReply<SearchData> = self
            .get(
                "/search/",
                &[("s", text.to_owned()), ("limit", limit.to_string())],
            )
            .await?;
        Ok(reply
            .data
            .items
            .into_iter()
            .filter_map(map_track)
            .take(limit)
            .collect())
    }

    async fn info(&self, id: &str) -> Result<ApiReply<TrackItem>> {
        self.get("/info/", &[("id", id.to_owned())]).await
    }

    async fn track_manifest(&self, id: &str, quality: &str) -> Result<ApiReply<ManifestReply>> {
        let mut next_url = self.endpoint("/track/");
        let mut params: Option<[(&str, String); 2]> =
            Some([("id", id.to_owned()), ("quality", quality.to_owned())]);

        for attempt in 0..10 {
            let mut request = self.client.get(next_url.clone());
            if let Some(query) = params.take() {
                request = request.query(&query);
            }
            let response = request
                .send()
                .await
                .map_err(|error| BackendError::Network(error.without_url()))?;
            if response.status() == StatusCode::TOO_MANY_REQUESTS {
                return Err(BackendError::RateLimited(
                    "TIDAL gateway rate limited the request (HTTP 429)".into(),
                ));
            }
            if matches!(
                response.status(),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) {
                return Err(BackendError::AuthenticationRequired(
                    "TIDAL gateway rejected the configured account/session".into(),
                ));
            }
            if response.status() == StatusCode::ACCEPTED {
                if attempt == 9 {
                    return Err(BackendError::Unavailable(
                        "TIDAL gateway playback queue did not complete in time".into(),
                    ));
                }
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| {
                        BackendError::Provider(
                            "TIDAL gateway returned 202 Accepted without a Location header".into(),
                        )
                    })?;
                next_url = self.playback_queue_url(location)?;
                let delay_secs = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.trim().parse::<u64>().ok())
                    .unwrap_or(1)
                    .min(2);
                if delay_secs > 0 {
                    tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                }
                continue;
            }
            let status = response.status();
            if !status.is_success() {
                return Err(BackendError::Provider(format!(
                    "TIDAL gateway returned HTTP {status}"
                )));
            }
            return response.json().await.map_err(|error| {
                BackendError::Provider(format!(
                    "invalid TIDAL gateway response: {}",
                    error.without_url()
                ))
            });
        }

        Err(BackendError::Unavailable(
            "TIDAL gateway playback queue did not complete in time".into(),
        ))
    }

    fn playback_queue_url(&self, location: &str) -> Result<Url> {
        let resolved = self.base_url.join(location.trim()).map_err(|_| {
            BackendError::InvalidUrl("TIDAL gateway returned an invalid queue Location URL".into())
        })?;
        if resolved.scheme() != self.base_url.scheme()
            || resolved.host_str() != self.base_url.host_str()
            || resolved.port_or_known_default() != self.base_url.port_or_known_default()
            || !resolved.path().starts_with("/playback/requests/")
        {
            return Err(BackendError::InvalidUrl(
                "TIDAL gateway queue Location must stay on /playback/requests/ on the configured host"
                    .into(),
            ));
        }
        Ok(resolved)
    }
}

fn validate_base_url(value: &str) -> Result<Url> {
    let url = Url::parse(value.trim())
        .map_err(|_| BackendError::InvalidUrl("invalid TIDAL gateway base URL".into()))?;
    let local_http = cfg!(test)
        && url.scheme() == "http"
        && url
            .host_str()
            .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
    if (url.scheme() != "https" && !local_http)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(BackendError::InvalidUrl(
            "TIDAL gateway must be an HTTPS base URL without credentials, query, or fragment"
                .into(),
        ));
    }
    Ok(url)
}

#[derive(Deserialize)]
struct ApiReply<T> {
    data: T,
}

#[derive(Deserialize, Default)]
struct SearchData {
    #[serde(default)]
    items: Vec<TrackItem>,
}

#[derive(Deserialize, Default)]
struct TrackItem {
    #[serde(default, deserialize_with = "string_or_number")]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    duration: Option<u64>,
    #[serde(default, rename = "allowStreaming")]
    allow_streaming: Option<bool>,
    #[serde(default, rename = "streamReady")]
    stream_ready: Option<bool>,
    #[serde(default, rename = "payToStream")]
    pay_to_stream: Option<bool>,
    #[serde(default, rename = "premiumStreamingOnly")]
    premium_streaming_only: Option<bool>,
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    artists: Vec<Person>,
    #[serde(default)]
    artist: Option<Person>,
    #[serde(default)]
    album: Option<AlbumSummary>,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Deserialize)]
struct Person {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct AlbumSummary {
    #[serde(default)]
    title: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    artwork: Option<String>,
}

fn map_track(item: TrackItem) -> Option<Track> {
    if item.id.is_empty() || item.title.trim().is_empty() {
        return None;
    }
    let mut title = item.title;
    if let Some(version) = item.version.filter(|v| !v.trim().is_empty()) {
        let suffix = format!(" ({})", version.trim());
        if !title.to_lowercase().ends_with(&suffix.to_lowercase()) {
            title.push_str(&suffix);
        }
    }
    let artists = if item.artists.is_empty() {
        item.artist.into_iter().map(|artist| artist.name).collect()
    } else {
        item.artists.into_iter().map(|artist| artist.name).collect()
    };
    Some(Track {
        provider: ProviderId::Tidal,
        id: item.id,
        title,
        artists,
        album: item
            .album
            .map(|album| album.title)
            .filter(|title| !title.is_empty()),
        isrc: item.isrc.filter(|isrc| !isrc.is_empty()),
        duration: item.duration.map(Duration::from_secs),
        format: None,
        license_url: None,
    })
}

fn string_or_number<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Id {
        Text(String),
        Number(u64),
    }
    Id::deserialize(deserializer).map(|id| match id {
        Id::Text(text) => text,
        Id::Number(number) => number.to_string(),
    })
}

#[derive(Deserialize)]
struct ManifestReply {
    #[serde(default, rename = "assetPresentation")]
    asset_presentation: String,
    #[serde(default, rename = "audioQuality")]
    audio_quality: String,
    #[serde(default, rename = "manifestMimeType")]
    manifest_mime_type: String,
    #[serde(default)]
    manifest: String,
    #[serde(default, rename = "bitDepth")]
    bit_depth: Option<u8>,
    #[serde(default, rename = "sampleRate")]
    sample_rate: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BtsManifest {
    #[serde(default, rename = "mimeType")]
    mime_type: String,
    #[serde(default)]
    codecs: String,
    #[serde(default)]
    encryption_type: String,
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default)]
    file_size: Option<u64>,
}

fn quality_name(quality: AudioQuality) -> &'static str {
    match quality {
        // BTS FLAC is the only currently supported manifest format. Ask for
        // LOSSLESS explicitly instead of accidentally receiving DASH hi-res.
        AudioQuality::Original | AudioQuality::Lossless | AudioQuality::High => "LOSSLESS",
        AudioQuality::Low => "LOW",
    }
}

fn safe_audio_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| {
        BackendError::InvalidUrl("TIDAL gateway returned an invalid media URL".into())
    })?;
    let local_http = cfg!(test)
        && url.scheme() == "http"
        && url
            .host_str()
            .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
    if (url.scheme() != "https" && !local_http)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(BackendError::InvalidUrl(
            "TIDAL gateway returned a media URL that is not safe HTTPS".into(),
        ));
    }
    Ok(url)
}

fn ensure_same_recording(requested: &Track, actual: &Track) -> Result<()> {
    if requested.provider != ProviderId::Tidal || actual.provider != ProviderId::Tidal {
        return Err(BackendError::Provider(
            "TIDAL source resolution received a track from another provider".into(),
        ));
    }
    let isrc_match = requested.isrc.as_deref().zip(actual.isrc.as_deref());
    if isrc_match.is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b)) {
        return Err(BackendError::Unavailable(
            "TIDAL gateway returned a recording with a different ISRC".into(),
        ));
    }
    let text_matches = normalize(&requested.title) == normalize(&actual.title)
        && requested.artists.iter().any(|requested_artist| {
            actual
                .artists
                .iter()
                .any(|artist| normalize(requested_artist) == normalize(artist))
        })
        && requested
            .album
            .as_deref()
            .zip(actual.album.as_deref())
            .is_none_or(|(a, b)| normalize(a) == normalize(b));
    let duration_matches = requested
        .duration
        .zip(actual.duration)
        .is_none_or(|(a, b)| a.abs_diff(b) <= Duration::from_secs(2));
    if !text_matches || !duration_matches {
        return Err(BackendError::Unavailable(
            "TIDAL gateway result does not match the requested recording".into(),
        ));
    }
    Ok(())
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[async_trait]
impl Provider for TidalHifiProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Tidal
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: true,
            requires_authentication: false,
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
        let tracks = self.search_tracks(text, limit).await?;
        Ok(SearchResults {
            tracks,
            albums: Vec::<Album>::new(),
            artists: Vec::<Artist>::new(),
        })
    }

    async fn track_metadata(&self, track: &Track) -> Result<crate::TrackMetadata> {
        let reply = self.info(&track.id).await?;
        let artwork_url = reply
            .data
            .album
            .as_ref()
            .and_then(|album| album.cover.as_ref().or(album.artwork.as_ref()))
            .filter(|url| url.starts_with("https://"))
            .cloned();
        let actual = map_track(reply.data).ok_or_else(|| {
            BackendError::Unavailable("TIDAL gateway returned invalid track metadata".into())
        })?;
        ensure_same_recording(track, &actual)?;
        Ok(crate::TrackMetadata {
            track: actual,
            artwork_url,
        })
    }

    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != ProviderId::Tidal || track.id.trim().is_empty() {
            return Err(BackendError::Provider(
                "TIDAL resolution requires a TIDAL source selected by internal matching".into(),
            ));
        }

        let info = self.info(&track.id).await?.data;
        let allow_streaming = info.allow_streaming.unwrap_or(false);
        let stream_ready = info.stream_ready.unwrap_or(false);
        if !allow_streaming || !stream_ready || info.pay_to_stream.unwrap_or(false) {
            return Err(BackendError::Unavailable(
                "TIDAL gateway reports this recording cannot be streamed by this account".into(),
            ));
        }
        if info.premium_streaming_only.unwrap_or(false) {
            return Err(BackendError::AuthenticationRequired(
                "TIDAL gateway reports premium access is required for this recording".into(),
            ));
        }
        let actual = map_track(info).ok_or_else(|| {
            BackendError::Unavailable("TIDAL gateway returned invalid track metadata".into())
        })?;
        ensure_same_recording(track, &actual)?;

        let manifest_reply = self
            .track_manifest(&track.id, quality_name(quality))
            .await?
            .data;
        if !manifest_reply
            .asset_presentation
            .eq_ignore_ascii_case("FULL")
        {
            return Err(BackendError::Unavailable(
                "TIDAL gateway returned a preview instead of the full recording".into(),
            ));
        }
        if !manifest_reply
            .manifest_mime_type
            .eq_ignore_ascii_case("application/vnd.tidal.bts")
        {
            return Err(BackendError::Unavailable(
                "TIDAL quality is not a supported progressive BTS/FLAC stream".into(),
            ));
        }
        let bytes = STANDARD
            .decode(manifest_reply.manifest.as_bytes())
            .map_err(|_| {
                BackendError::Provider("TIDAL gateway returned an invalid encoded manifest".into())
            })?;
        let manifest: BtsManifest = serde_json::from_slice(&bytes).map_err(|_| {
            BackendError::Provider("TIDAL gateway returned an invalid BTS manifest".into())
        })?;
        if !manifest.mime_type.eq_ignore_ascii_case("audio/flac")
            || !manifest.codecs.eq_ignore_ascii_case("flac")
            || !manifest.encryption_type.eq_ignore_ascii_case("NONE")
        {
            return Err(BackendError::Unavailable(
                "TIDAL stream is not an unencrypted FLAC asset".into(),
            ));
        }
        let raw_url = manifest.urls.first().ok_or_else(|| {
            BackendError::Unavailable("TIDAL BTS manifest contains no media URL".into())
        })?;
        let url = safe_audio_url(raw_url)?;
        Ok(StreamDescriptor {
            // Signed CDN query parameters are required to play. StreamDescriptor's
            // Debug implementation strips query and fragment to avoid leaking them.
            url: url.into(),
            headers: Vec::new(),
            format: Some(AudioFormat {
                codec: "flac".into(),
                sample_rate_hz: manifest_reply.sample_rate,
                bit_depth: manifest_reply.bit_depth,
                channels: None,
                bitrate_kbps: None,
            }),
            advertised_quality: Some(manifest_reply.audio_quality),
            content_length_bytes: manifest.file_size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, routing::get};
    use serde_json::{Value, json};
    use std::{collections::HashMap, net::SocketAddr};

    const FLAC_BTS: &str = "application/vnd.tidal.bts";
    const FLAC_URL: &str = "https://cdn.example.test/audio.flac?token=secret";

    async fn fixture_server(
        info: Value,
        track: Value,
    ) -> (TidalHifiProvider, tokio::task::JoinHandle<()>) {
        let search_info = info.clone();
        let app = Router::new()
            .route(
                "/search/",
                get(move |Query(params): Query<HashMap<String, String>>| {
                    let info = search_info.clone();
                    async move {
                        assert!(params.contains_key("s"));
                        assert!(!params.contains_key("id"));
                        Json(json!({"version":"test","data":{"items":[info]}}))
                    }
                }),
            )
            .route(
                "/info/",
                get(move |Query(_params): Query<HashMap<String, String>>| {
                    let info = info.clone();
                    async move { Json(json!({"version":"test","data":info})) }
                }),
            )
            .route(
                "/track/",
                get(move |Query(params): Query<HashMap<String, String>>| {
                    let track = track.clone();
                    async move {
                        assert_eq!(params.get("quality").map(String::as_str), Some("LOSSLESS"));
                        Json(json!({"version":"test","data":track}))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = TidalHifiProvider::new(format!("http://{address}")).unwrap();
        (provider, server)
    }

    fn track_info() -> Value {
        json!({
            "id":"12345", "title":"Song", "duration":180,
            "allowStreaming":true,"streamReady":true,
            "payToStream":false,"premiumStreamingOnly":false,
            "isrc":"USAAA1234567","audioQuality":"LOSSLESS",
            "artists":[{"name":"Artist"}], "album":{"title":"Album"}
        })
    }

    fn bts(asset_presentation: &str, encryption: &str) -> Value {
        let manifest = json!({
            "mimeType":"audio/flac", "codecs":"flac",
            "encryptionType":encryption,"urls":[FLAC_URL],"fileSize":12345
        });
        json!({
            "trackId":12345,"assetPresentation":asset_presentation,
            "audioQuality":"LOSSLESS","manifestMimeType":FLAC_BTS,
            "manifest":STANDARD.encode(serde_json::to_vec(&manifest).unwrap()),
            "bitDepth":16,"sampleRate":44100
        })
    }

    fn source_track() -> Track {
        Track {
            provider: ProviderId::Tidal,
            id: "12345".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: Some("USAAA1234567".into()),
            duration: Some(Duration::from_secs(180)),
            format: None,
            license_url: None,
        }
    }

    #[tokio::test]
    async fn searches_catalogue_text_not_user_supplied_ids() {
        let (provider, server) = fixture_server(track_info(), bts("FULL", "NONE")).await;
        let results = provider
            .search(&SearchQuery::new("Song Artist Album"))
            .await
            .unwrap();
        assert_eq!(results.tracks.len(), 1);
        assert_eq!(results.tracks[0].id, "12345");
        assert_eq!(results.tracks[0].artists, ["Artist"]);
        server.abort();
    }

    #[tokio::test]
    async fn resolves_progressive_unencrypted_flac_and_keeps_quality_fields() {
        let (provider, server) = fixture_server(track_info(), bts("FULL", "NONE")).await;
        let descriptor = provider
            .resolve(&source_track(), AudioQuality::Lossless)
            .await
            .unwrap();
        assert_eq!(descriptor.format.as_ref().unwrap().codec, "flac");
        assert_eq!(
            descriptor.format.as_ref().unwrap().sample_rate_hz,
            Some(44_100)
        );
        assert_eq!(descriptor.format.as_ref().unwrap().bit_depth, Some(16));
        assert_eq!(descriptor.advertised_quality.as_deref(), Some("LOSSLESS"));
        assert_eq!(descriptor.content_length_bytes, Some(12345));
        assert!(format!("{descriptor:?}").contains("cdn.example.test/audio.flac"));
        assert!(!format!("{descriptor:?}").contains("secret"));
        assert!(descriptor.url.contains("token=secret"));
        server.abort();
    }

    #[tokio::test]
    async fn rejects_preview_and_encrypted_or_non_bts_manifests() {
        let (provider, server) = fixture_server(track_info(), bts("PREVIEW", "NONE")).await;
        assert!(
            provider
                .resolve(&source_track(), AudioQuality::Lossless)
                .await
                .is_err()
        );
        server.abort();

        let (provider, server) = fixture_server(track_info(), bts("FULL", "AES")).await;
        assert!(
            provider
                .resolve(&source_track(), AudioQuality::Lossless)
                .await
                .is_err()
        );
        server.abort();

        let mut dash = bts("FULL", "NONE");
        dash["manifestMimeType"] = json!("application/dash+xml");
        let (provider, server) = fixture_server(track_info(), dash).await;
        assert!(
            provider
                .resolve(&source_track(), AudioQuality::Lossless)
                .await
                .is_err()
        );
        server.abort();
    }

    #[tokio::test]
    async fn rejects_a_different_recording_even_when_gateway_returns_audio() {
        let mut mismatched = track_info();
        mismatched["title"] = json!("Different Song");
        let (provider, server) = fixture_server(mismatched, bts("FULL", "NONE")).await;
        assert!(
            provider
                .resolve(&source_track(), AudioQuality::Lossless)
                .await
                .is_err()
        );
        server.abort();
    }

    #[tokio::test]
    async fn resolves_queued_playback_request_on_202_accepted() {
        use axum::http::{HeaderValue, StatusCode};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let polls = Arc::new(AtomicUsize::new(0));
        let info = track_info();
        let track = bts("FULL", "NONE");
        let app = Router::new()
            .route(
                "/info/",
                get(move || {
                    let info = info.clone();
                    async move { Json(json!({"version":"test","data":info})) }
                }),
            )
            .route(
                "/track/",
                get(|| async move {
                    let mut response = axum::response::Response::new(axum::body::Body::empty());
                    *response.status_mut() = StatusCode::ACCEPTED;
                    response.headers_mut().insert(
                        axum::http::header::LOCATION,
                        HeaderValue::from_static("/playback/requests/req-1"),
                    );
                    response.headers_mut().insert(
                        axum::http::header::RETRY_AFTER,
                        HeaderValue::from_static("0"),
                    );
                    response
                }),
            )
            .route(
                "/playback/requests/req-1",
                get({
                    let polls = Arc::clone(&polls);
                    move || {
                        let polls = Arc::clone(&polls);
                        let track = track.clone();
                        async move {
                            let count = polls.fetch_add(1, Ordering::SeqCst);
                            if count == 0 {
                                let mut response =
                                    axum::response::Response::new(axum::body::Body::empty());
                                *response.status_mut() = StatusCode::ACCEPTED;
                                response.headers_mut().insert(
                                    axum::http::header::LOCATION,
                                    HeaderValue::from_static("/playback/requests/req-1"),
                                );
                                response.headers_mut().insert(
                                    axum::http::header::RETRY_AFTER,
                                    HeaderValue::from_static("0"),
                                );
                                return response;
                            }
                            let body = serde_json::to_vec(&json!({"version":"test","data":track}))
                                .unwrap();
                            let mut response =
                                axum::response::Response::new(axum::body::Body::from(body));
                            *response.status_mut() = StatusCode::OK;
                            response.headers_mut().insert(
                                axum::http::header::CONTENT_TYPE,
                                HeaderValue::from_static("application/json"),
                            );
                            response
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let provider = TidalHifiProvider::new(format!("http://{address}")).unwrap();
        let descriptor = provider
            .resolve(&source_track(), AudioQuality::Lossless)
            .await
            .unwrap();
        assert_eq!(descriptor.format.as_ref().unwrap().codec, "flac");
        assert_eq!(polls.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[test]
    fn requires_explicit_https_endpoint_and_has_no_implicit_public_host() {
        assert!(TidalHifiProvider::new("http://example.com").is_err());
        assert!(TidalHifiProvider::new("https://user:pass@example.com").is_err());
        assert!(TidalHifiProvider::new("https://gateway.example").is_ok());
    }
}
