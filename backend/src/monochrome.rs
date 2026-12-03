//! Experimental audio source using the public Monochrome tracks API.
//!
//! The app's visible catalogue remains YouTube Music. This adapter is only
//! queried internally after a selected YTM track needs a playback source.

use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{StatusCode, Url, header};
use serde::Deserialize;

use crate::{
    AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result, SearchQuery,
    SearchResults, StreamDescriptor, Track,
};

const DEFAULT_BASE: &str = "https://tracks.monochrome.st";
const MAX_RESULTS: usize = 50;
const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;
const FLAC_STREAMINFO_BYTES: usize = 42;
const MAX_PROBE_CHUNK_BYTES: usize = 256 * 1024;
const DURATION_TOLERANCE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
enum MonochromeMode {
    Streamer,
    Relay,
}

#[derive(Clone)]
pub struct MonochromeProvider {
    client: reqwest::Client,
    base: Url,
    mode: MonochromeMode,
}

#[derive(Deserialize)]
struct SearchReply {
    #[serde(default)]
    tracks: Vec<Item>,
}

#[derive(Deserialize)]
struct RelaySearchReply {
    #[serde(default)]
    data: Vec<RelayItem>,
}

#[derive(Deserialize)]
struct RelayItem {
    #[serde(default)]
    id: Option<Id>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    isrc: Option<String>,
}

impl RelayItem {
    fn into_track(self) -> Option<Track> {
        let id = self.id.map(Id::into_string).map(|v| v.trim().to_owned())?;
        if !valid_track_id(&id) {
            return None;
        }
        let title = self
            .title
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())?;
        let artists: Vec<String> = self
            .artist
            .unwrap_or_default()
            .split('&')
            .map(|part| part.trim().to_owned())
            .filter(|part| !part.is_empty())
            .collect();
        if artists.is_empty() {
            return None;
        }
        Some(Track {
            provider: ProviderId::Monochrome,
            id,
            title,
            artists,
            album: self
                .album
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty()),
            isrc: self.isrc.filter(|v| !v.trim().is_empty()),
            duration: self.duration.and_then(duration),
            format: None,
            license_url: None,
        })
    }
}

#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    id: Option<Id>,
    #[serde(default, rename = "trackId")]
    track_id: Option<Id>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artists: Vec<Artist>,
    #[serde(default, rename = "artistNames")]
    artist_names: Vec<String>,
    #[serde(default, rename = "artistName")]
    artist_name: Option<String>,
    #[serde(default)]
    album: Option<Album>,
    #[serde(default, rename = "albumTitle")]
    album_title: Option<String>,
    #[serde(default, rename = "releaseTitle")]
    release_title: Option<String>,
    #[serde(default)]
    release: Option<Album>,
    #[serde(default, alias = "durationMs")]
    duration: Option<f64>,
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    playable: Option<bool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Id {
    Text(String),
    Number(u64),
}

impl Id {
    fn into_string(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Number(number) => number.to_string(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Artist {
    Named {
        #[serde(alias = "displayName")]
        name: String,
    },
    Text(String),
}

impl Artist {
    fn into_string(self) -> String {
        match self {
            Self::Named { name } | Self::Text(name) => name,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Album {
    Object { title: String },
    Text(String),
}

impl Album {
    fn into_string(self) -> String {
        match self {
            Self::Object { title } | Self::Text(title) => title,
        }
    }
}

impl Item {
    fn into_track(self) -> Option<Track> {
        if self.playable == Some(false) {
            return None;
        }
        let raw_id = self.track_id.or(self.id)?.into_string();
        let id = raw_id
            .strip_prefix("tracks:track:")
            .or_else(|| raw_id.strip_prefix("tracks:"))
            .unwrap_or(&raw_id)
            .to_owned();
        let title = self.title?.trim().to_owned();
        if !valid_track_id(&id) || title.is_empty() {
            return None;
        }

        let mut artists = self
            .artists
            .into_iter()
            .map(Artist::into_string)
            .filter(|name| !name.trim().is_empty())
            .collect::<Vec<_>>();
        if artists.is_empty() {
            artists = self
                .artist_names
                .into_iter()
                .filter(|name| !name.trim().is_empty())
                .collect();
        }
        if artists.is_empty() {
            artists.extend(self.artist_name.filter(|name| !name.trim().is_empty()));
        }

        let album = self
            .album
            .map(Album::into_string)
            .or(self.album_title)
            .or(self.release_title)
            .or_else(|| self.release.map(Album::into_string))
            .filter(|name| !name.trim().is_empty());

        Some(Track {
            provider: ProviderId::Monochrome,
            id,
            title,
            artists,
            album,
            isrc: self.isrc.filter(|value| !value.trim().is_empty()),
            duration: self.duration.and_then(duration),
            format: None,
            license_url: None,
        })
    }
}

impl MonochromeProvider {
    pub fn new() -> Result<Self> {
        Self::with_base(DEFAULT_BASE)
    }

    pub fn from_env() -> Result<Self> {
        if let Ok(relay) = std::env::var("KAZZU_MONOCHROME_RELAY_URL") {
            let trimmed = relay.trim();
            if !trimmed.is_empty() {
                return Self::with_relay(trimmed);
            }
        }
        if let Ok(base) = std::env::var("KAZZU_MONOCHROME_URL") {
            let trimmed = base.trim();
            if !trimmed.is_empty() {
                return Self::with_base(trimmed);
            }
        }
        Self::new()
    }

    pub fn with_relay(base: &str) -> Result<Self> {
        Self::with_mode(base, MonochromeMode::Relay)
    }

    fn with_base(base: &str) -> Result<Self> {
        Self::with_mode(base, MonochromeMode::Streamer)
    }

    fn with_mode(base: &str, mode: MonochromeMode) -> Result<Self> {
        let base = Url::parse(base)
            .map_err(|_| BackendError::InvalidUrl("invalid Monochrome base URL".into()))?;
        let loopback_http = cfg!(test)
            && base.scheme() == "http"
            && base
                .host_str()
                .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
        if (base.scheme() != "https" && !loopback_http)
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(BackendError::InvalidUrl(
                "Monochrome endpoint must be HTTPS without URL credentials".into(),
            ));
        }

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .read_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(8))
            .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { client, base, mode })
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        {
            let mut path = url.path_segments_mut().map_err(|_| {
                BackendError::InvalidUrl("Monochrome base URL cannot accept a path".into())
            })?;
            path.pop_if_empty();
            for segment in segments {
                path.push(segment);
            }
        }
        Ok(url)
    }

    async fn read_json<T: for<'de> Deserialize<'de>>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T> {
        let response = request
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "Monochrome rate limited the request".into(),
            ));
        }
        let response = response.error_for_status().map_err(|error| {
            BackendError::Unavailable(format!(
                "Monochrome catalogue request failed: {}",
                error.without_url()
            ))
        })?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_JSON_BYTES as u64)
        {
            return Err(BackendError::Unavailable(
                "Monochrome catalogue response exceeded the size limit".into(),
            ));
        }

        let mut stream = response.bytes_stream();
        let mut body = Vec::with_capacity(8 * 1024);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| BackendError::Network(error.without_url()))?;
            if body.len().saturating_add(chunk.len()) > MAX_JSON_BYTES {
                return Err(BackendError::Unavailable(
                    "Monochrome catalogue response exceeded the size limit".into(),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|error| {
            BackendError::Unavailable(format!("invalid Monochrome response: {error}"))
        })
    }

    async fn probe_flac(
        &self,
        url: &Url,
        relay_header: bool,
    ) -> Result<(crate::AudioFormat, u64, u64, Option<Url>)> {
        let mut req = self.client.get(url.clone()).header(
            header::RANGE,
            format!("bytes=0-{}", FLAC_STREAMINFO_BYTES - 1),
        );
        if relay_header {
            req = req.header("X-Relay-Client", "relay/2");
        }
        let response = req
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "Monochrome audio endpoint rate limited the request".into(),
            ));
        }
        if status != StatusCode::PARTIAL_CONTENT {
            return Err(BackendError::Unavailable(format!(
                "Monochrome audio endpoint did not honor the bounded range probe (HTTP {status})"
            )));
        }

        let content_range = response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        let (range_start, range_end, length) =
            parse_content_range(content_range).ok_or_else(|| {
                BackendError::Unavailable(
                    "Monochrome returned an invalid Content-Range for the audio probe".into(),
                )
            })?;
        if range_start != 0 || range_end != FLAC_STREAMINFO_BYTES as u64 - 1 || length <= range_end
        {
            return Err(BackendError::Unavailable(
                "Monochrome returned the wrong byte range for the audio probe".into(),
            ));
        }

        if response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                !value.to_ascii_lowercase().contains("audio/flac")
                    && !value
                        .to_ascii_lowercase()
                        .contains("application/octet-stream")
            })
        {
            return Err(BackendError::Unavailable(
                "Monochrome did not return a FLAC-compatible content type".into(),
            ));
        }

        let relay_stream = response
            .headers()
            .get("X-Relay-Stream")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| Url::parse(raw).ok())
            .filter(|resolved| {
                resolved.scheme() == self.base.scheme()
                    && resolved.host_str() == self.base.host_str()
                    && resolved.port_or_known_default() == self.base.port_or_known_default()
            });
        let mut stream = response.bytes_stream();
        let mut prefix = Vec::with_capacity(FLAC_STREAMINFO_BYTES);
        while prefix.len() < FLAC_STREAMINFO_BYTES {
            let Some(chunk) = stream.next().await else {
                break;
            };
            let chunk = chunk.map_err(|error| BackendError::Network(error.without_url()))?;
            if chunk.len() > MAX_PROBE_CHUNK_BYTES {
                return Err(BackendError::Unavailable(
                    "Monochrome audio probe chunk exceeded the size limit".into(),
                ));
            }
            let take = (FLAC_STREAMINFO_BYTES - prefix.len()).min(chunk.len());
            prefix.extend_from_slice(&chunk[..take]);
        }

        if prefix.len() != FLAC_STREAMINFO_BYTES {
            return Err(BackendError::Unavailable(
                "Monochrome audio probe returned an incomplete FLAC header".into(),
            ));
        }
        let (format, total_frames) = crate::flac::stream_info(&prefix)?;
        Ok((format, total_frames, length, relay_stream))
    }
}

fn valid_track_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
}

fn duration(raw: f64) -> Option<Duration> {
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    // The Monochrome client normalizer accepts both seconds and milliseconds.
    let seconds = if raw > 1_000.0 { raw / 1_000.0 } else { raw };
    if seconds > 24.0 * 60.0 * 60.0 {
        return None;
    }
    Some(Duration::from_millis((seconds * 1_000.0).round() as u64))
}

fn parse_content_range(content_range: &str) -> Option<(u64, u64, u64)> {
    let (range, total) = content_range.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}

fn duration_matches(frames: u64, sample_rate: u32, selected: Option<Duration>) -> bool {
    if frames == 0 || sample_rate == 0 {
        return false;
    }
    let Some(selected) = selected else {
        return true;
    };
    let actual = Duration::from_secs_f64(frames as f64 / f64::from(sample_rate));
    actual.abs_diff(selected) <= DURATION_TOLERANCE
}

#[async_trait]
impl Provider for MonochromeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Monochrome
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: true,
            requires_authentication: false,
            requires_subscription: false,
            experimental: true,
        }
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        let text = query.text.trim();
        let limit = query.limit.min(MAX_RESULTS);
        if text.is_empty() || limit == 0 {
            return Ok(SearchResults::default());
        }
        let tracks = match self.mode {
            MonochromeMode::Streamer => {
                let url = self.endpoint(&["search", "tracks"])?;
                let response: SearchReply = self
                    .read_json(
                        self.client
                            .get(url)
                            .query(&[("q", text), ("limit", &limit.to_string())]),
                    )
                    .await?;
                response
                    .tracks
                    .into_iter()
                    .filter_map(Item::into_track)
                    .take(limit)
                    .collect()
            }
            MonochromeMode::Relay => {
                let url = self.endpoint(&["search"])?;
                let response: RelaySearchReply = self
                    .read_json(
                        self.client
                            .get(url)
                            .header("X-Relay-Client", "relay/2")
                            .query(&[("q", text), ("n", &limit.to_string())]),
                    )
                    .await?;
                response
                    .data
                    .into_iter()
                    .filter_map(RelayItem::into_track)
                    .take(limit)
                    .collect()
            }
        };
        Ok(SearchResults {
            tracks,
            ..Default::default()
        })
    }

    async fn resolve(&self, track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != self.id() || !valid_track_id(&track.id) {
            return Err(BackendError::Provider(
                "Monochrome resolution requires a valid internal track ID".into(),
            ));
        }
        let (probe_url, is_relay) = match self.mode {
            MonochromeMode::Streamer => (self.endpoint(&["track", &track.id])?, false),
            MonochromeMode::Relay => {
                let mut u = self.endpoint(&["s", &track.id])?;
                u.set_query(Some("q=flac"));
                (u, true)
            }
        };
        let (format, frames, content_length_bytes, relay_stream) =
            self.probe_flac(&probe_url, is_relay).await?;
        if !duration_matches(
            frames,
            format.sample_rate_hz.unwrap_or_default(),
            track.duration,
        ) {
            return Err(BackendError::Unavailable(
                "Monochrome FLAC duration does not match the selected track".into(),
            ));
        }
        let final_url = if is_relay {
            relay_stream.ok_or_else(|| {
                BackendError::Unavailable(
                    "Monochrome relay did not return a same-origin X-Relay-Stream URL".into(),
                )
            })?
        } else {
            probe_url
        };
        Ok(StreamDescriptor {
            url: final_url.to_string(),
            headers: Vec::new(),
            format: Some(format),
            advertised_quality: Some("LOSSLESS (Monochrome service label)".into()),
            content_length_bytes: Some(content_length_bytes),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Path, Query},
        http::{HeaderMap, HeaderValue},
        routing::get,
    };
    use rodio::Source;
    use serde_json::json;
    use std::{
        collections::HashMap,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::sync::Mutex;

    fn flac_prefix(sample_rate: u32, channels: u16, bit_depth: u8) -> Vec<u8> {
        let mut bytes = vec![0; FLAC_STREAMINFO_BYTES];
        bytes[..4].copy_from_slice(b"fLaC");
        bytes[4] = 0;
        bytes[5..8].copy_from_slice(&[0, 0, 34]);
        bytes[8..12].copy_from_slice(&[0x10, 0x00, 0x10, 0x00]);
        let packed = (u64::from(sample_rate) << 44)
            | (u64::from(channels - 1) << 41)
            | (u64::from(bit_depth - 1) << 36)
            | (u64::from(sample_rate) * 200);
        bytes[18..26].copy_from_slice(&packed.to_be_bytes());
        bytes
    }

    #[test]
    fn duration_accepts_seconds_and_milliseconds_without_panicking() {
        assert_eq!(duration(203.0), Some(Duration::from_secs(203)));
        assert_eq!(duration(203_400.0), Some(Duration::from_millis(203_400)));
        assert_eq!(duration(f64::NAN), None);
        assert_eq!(duration(f64::INFINITY), None);
        assert_eq!(duration(0.0), None);
        assert_eq!(duration(100_000_000.0), None);
    }

    #[test]
    fn parses_detected_flac_parameters_not_service_labels() {
        let (format, frames) = crate::flac::stream_info(&flac_prefix(96_000, 2, 24)).unwrap();
        assert_eq!(format.codec, "flac");
        assert_eq!(format.sample_rate_hz, Some(96_000));
        assert_eq!(format.channels, Some(2));
        assert_eq!(format.bit_depth, Some(24));
        assert_eq!(frames, 19_200_000);
        assert!(crate::flac::stream_info(b"not flac").is_err());
    }

    #[tokio::test]
    async fn searches_text_limits_results_and_maps_normalized_metadata() {
        let app = Router::new().route(
            "/search/tracks",
            get(|Query(query): Query<HashMap<String, String>>| async move {
                assert_eq!(query["q"], "Artist Song");
                assert_eq!(query["limit"], "1");
                Json(json!({"tracks":[
                    {"trackId":"tracks:track:123","title":"Song","artists":[{"displayName":"Artist"}],"album":{"title":"Album"},"duration":203000,"isrc":"USABC1234567"},
                    {"id":"124","title":"Ignored","artists":["Artist"]}
                ]}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MonochromeProvider::with_base(&base).unwrap();
        let results = provider
            .search(&SearchQuery {
                text: "Artist Song".into(),
                limit: 1,
            })
            .await
            .unwrap();
        assert_eq!(results.tracks.len(), 1);
        let track = &results.tracks[0];
        assert_eq!(track.provider, ProviderId::Monochrome);
        assert_eq!(track.id, "123");
        assert_eq!(track.title, "Song");
        assert_eq!(track.artists, ["Artist"]);
        assert_eq!(track.album.as_deref(), Some("Album"));
        assert_eq!(track.duration, Some(Duration::from_millis(203_000)));
        assert_eq!(track.isrc.as_deref(), Some("USABC1234567"));
        server.abort();
    }

    #[test]
    fn excludes_unplayable_items_and_accepts_display_name_artists() {
        let playable: Item = serde_json::from_value(json!({
            "id":"123", "title":"Song", "artists":[{"displayName":"Artist"}], "playable":true
        }))
        .unwrap();
        assert_eq!(playable.into_track().unwrap().artists, ["Artist"]);
        let unavailable: Item = serde_json::from_value(json!({
            "id":"124", "title":"Song", "artists":[{"displayName":"Artist"}], "playable":false
        }))
        .unwrap();
        assert!(unavailable.into_track().is_none());
    }

    #[test]
    fn content_range_requires_a_numeric_total() {
        assert_eq!(parse_content_range("bytes 0-41/1000"), Some((0, 41, 1000)));
        assert_eq!(parse_content_range("bytes 0-41/*"), None);
        assert_eq!(parse_content_range("bytes 0-41/nope"), None);
    }

    #[tokio::test]
    async fn rejects_bad_search_matches_using_shared_strict_matcher() {
        let app = Router::new().route(
            "/search/tracks",
            get(|| async {
                Json(json!({"tracks":[
                    {"id":"1","title":"Song","artists":[{"name":"Artist"}],"album":"Album","duration":200000},
                    {"id":"2","title":"Song (Live)","artists":[{"name":"Artist"}],"album":"Album","duration":200000},
                    {"id":"3","title":"Song","artists":[{"name":"Wrong Artist"}],"album":"Album","duration":200000}
                ]}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MonochromeProvider::with_base(&base).unwrap();
        let results = provider
            .search(&SearchQuery::new("Artist Song"))
            .await
            .unwrap();
        let catalog = Track {
            provider: ProviderId::YouTubeMusic,
            id: "yt-id".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_secs(200)),
            format: None,
            license_url: None,
        };
        let matches = results
            .tracks
            .iter()
            .filter(|candidate| crate::same_recording(&catalog, candidate))
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "1");
        server.abort();
    }

    #[tokio::test]
    async fn resolve_requests_only_a_bounded_range_and_detects_real_quality() {
        let requested_ranges = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requested_ranges);
        let app = Router::new().route(
            "/track/{id}",
            get(move |Path(id): Path<String>, headers: HeaderMap| {
                let captured = Arc::clone(&captured);
                async move {
                    assert_eq!(id, "track_123");
                    captured.lock().await.push(
                        headers
                            .get(header::RANGE)
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .to_owned(),
                    );
                    let mut response = axum::response::Response::new(axum::body::Body::from(
                        flac_prefix(44_100, 2, 16),
                    ));
                    *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                    response
                        .headers_mut()
                        .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/flac"));
                    response.headers_mut().insert(
                        header::CONTENT_RANGE,
                        HeaderValue::from_static("bytes 0-41/1000"),
                    );
                    response
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MonochromeProvider::with_base(&base).unwrap();
        let track = Track {
            provider: ProviderId::Monochrome,
            id: "track_123".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_secs(200)),
            format: None,
            license_url: None,
        };
        let descriptor = provider
            .resolve(&track, AudioQuality::Original)
            .await
            .unwrap();
        assert_eq!(descriptor.format.as_ref().unwrap().codec, "flac");
        assert_eq!(
            descriptor.format.as_ref().unwrap().sample_rate_hz,
            Some(44_100)
        );
        assert_eq!(descriptor.format.as_ref().unwrap().bit_depth, Some(16));
        assert_eq!(descriptor.content_length_bytes, Some(1000));
        assert_eq!(&*requested_ranges.lock().await, &["bytes=0-41"]);
        server.abort();
    }

    #[tokio::test]
    async fn resolve_rejects_invalid_ids_and_non_flac_audio() {
        let app = Router::new().route(
            "/track/{id}",
            get(|| async {
                let mut response = axum::response::Response::new(axum::body::Body::from(
                    flac_prefix(44_100, 2, 16),
                ));
                *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                response
                    .headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
                response.headers_mut().insert(
                    header::CONTENT_RANGE,
                    HeaderValue::from_static("bytes 0-41/1000"),
                );
                response
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MonochromeProvider::with_base(&base).unwrap();
        let mut track = Track {
            provider: ProviderId::Monochrome,
            id: "../other-host".into(),
            title: "Song".into(),
            artists: vec![],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: None,
        };
        assert!(
            provider
                .resolve(&track, AudioQuality::Original)
                .await
                .is_err()
        );
        track.id = "123".into();
        assert!(
            provider
                .resolve(&track, AudioQuality::Original)
                .await
                .is_err()
        );
        server.abort();
    }

    struct FakeYouTubeCatalog {
        track: Track,
    }

    #[async_trait]
    impl Provider for FakeYouTubeCatalog {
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

        async fn search(&self, _query: &SearchQuery) -> Result<SearchResults> {
            Ok(SearchResults {
                tracks: vec![self.track.clone()],
                ..Default::default()
            })
        }

        async fn resolve(
            &self,
            _track: &Track,
            _quality: AudioQuality,
        ) -> Result<StreamDescriptor> {
            Err(BackendError::Unavailable("YTM is catalogue-only".into()))
        }
    }

    #[tokio::test]
    async fn registry_keeps_ytmusic_visible_and_uses_monochrome_only_for_selected_source() {
        let search_hits = Arc::new(AtomicUsize::new(0));
        let captured_hits = Arc::clone(&search_hits);
        let fixture =
            Arc::<[u8]>::from(include_bytes!("../tests/fixtures/muzo-synthetic.flac").as_slice());
        let fixture_len = fixture.len();
        let app = Router::new()
            .route(
                "/search/tracks",
                get(move |Query(_query): Query<HashMap<String, String>>| {
                    let hits = Arc::clone(&captured_hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(json!({"tracks":[{
                            "id":"123","title":"Song","artists":[{"name":"Artist"}],
                            "album":{"title":"Album"},"duration":0.1,"isrc":"USABC1234567"
                        }]}))
                    }
                }),
            )
            .route(
                "/track/{id}",
                get(move |Path(_id): Path<String>, headers: HeaderMap| {
                    let fixture = Arc::clone(&fixture);
                    async move {
                        let mut response = if let Some(range) = headers
                            .get(header::RANGE)
                            .and_then(|value| value.to_str().ok())
                        {
                            let (start, end) = range
                                .strip_prefix("bytes=")
                                .and_then(|range| range.split_once('-'))
                                .expect("range syntax");
                            let start = start.parse::<usize>().unwrap();
                            let end = if end.is_empty() {
                                fixture.len() - 1
                            } else {
                                end.parse::<usize>().unwrap().min(fixture.len() - 1)
                            };
                            assert!(start <= end && end < fixture.len());
                            let mut response = axum::response::Response::new(
                                axum::body::Body::from(fixture[start..=end].to_vec()),
                            );
                            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                            response.headers_mut().insert(
                                header::CONTENT_RANGE,
                                HeaderValue::from_str(&format!(
                                    "bytes {start}-{end}/{fixture_len}"
                                ))
                                .unwrap(),
                            );
                            response
                        } else {
                            axum::response::Response::new(axum::body::Body::from(fixture.to_vec()))
                        };
                        response
                            .headers_mut()
                            .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/flac"));
                        response
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let selected = Track {
            provider: ProviderId::YouTubeMusic,
            id: "yt-video-id".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_millis(100)),
            format: None,
            license_url: None,
        };
        let mut registry = crate::ProviderRegistry::new();
        registry.register(Arc::new(FakeYouTubeCatalog {
            track: selected.clone(),
        }));
        registry.register(Arc::new(MonochromeProvider::with_base(&base).unwrap()));

        let visible = registry.search(&SearchQuery::new("Song")).await;
        assert_eq!(
            visible.results.tracks.as_slice(),
            std::slice::from_ref(&selected)
        );
        assert_eq!(search_hits.load(Ordering::SeqCst), 0);

        let sources = registry.sources_for(&selected).await;
        assert!(sources.failures.is_empty(), "{:?}", sources.failures);
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);
        assert_eq!(sources.sources.len(), 1);
        assert_eq!(sources.sources[0].provider, ProviderId::Monochrome);

        let descriptor = registry
            .resolve_with_fallback(&selected, &sources.sources, AudioQuality::Lossless)
            .await
            .unwrap();
        let format = descriptor.format.as_ref().unwrap();
        assert_eq!(format.sample_rate_hz, Some(44_100));
        assert_eq!(format.bit_depth, Some(16));
        assert_eq!(descriptor.content_length_bytes, Some(fixture_len as u64));

        let (samples, duration, non_silent) = tokio::task::spawn_blocking(move || {
            let decoder = crate::decode_stream(&descriptor).unwrap();
            let samples_per_second =
                f64::from(decoder.sample_rate().get()) * f64::from(decoder.channels().get());
            let (samples, non_silent) = decoder
                .fold((0_u64, false), |(count, non_silent), sample| {
                    (count + 1, non_silent || sample.abs() > 0.001)
                });
            (
                samples,
                Duration::from_secs_f64(samples as f64 / samples_per_second),
                non_silent,
            )
        })
        .await
        .unwrap();
        assert!(non_silent);
        assert_eq!(samples, 8_820);
        assert_eq!(duration, Duration::from_millis(100));
        server.abort();
    }
    #[tokio::test]
    async fn relay_mode_searches_and_resolves_same_origin_stream() {
        let prefix = flac_prefix(44_100, 2, 16);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stream_url = format!("{base}/stream/r1");

        let app = Router::new()
            .route(
                "/search",
                get(
                    |headers: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                        assert_eq!(headers.get("X-Relay-Client").unwrap(), "relay/2");
                        assert_eq!(q["q"], "Artist Relay");
                        Json(json!({"data": [{
                            "id": "r1",
                            "title": "Relay Song",
                            "artist": "Artist",
                            "album": "Album",
                            "duration": 200
                        }]}))
                    },
                ),
            )
            .route(
                "/s/r1",
                get({
                    let prefix = prefix.clone();
                    let stream_url = stream_url.clone();
                    move |headers: HeaderMap| async move {
                        assert_eq!(headers.get("X-Relay-Client").unwrap(), "relay/2");
                        (
                            axum::http::StatusCode::PARTIAL_CONTENT,
                            [
                                (header::CONTENT_TYPE, "audio/flac".to_string()),
                                (
                                    header::CONTENT_RANGE,
                                    format!("bytes 0-{}/512", FLAC_STREAMINFO_BYTES - 1),
                                ),
                                (
                                    header::HeaderName::from_static("x-relay-stream"),
                                    stream_url,
                                ),
                            ],
                            prefix,
                        )
                    }
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = MonochromeProvider::with_relay(&base).unwrap();
        let res = provider
            .search(&SearchQuery::new("Artist Relay"))
            .await
            .unwrap();
        assert_eq!(res.tracks.len(), 1);
        let desc = provider
            .resolve(&res.tracks[0], AudioQuality::Lossless)
            .await
            .unwrap();
        assert_eq!(desc.url, stream_url);
        assert_eq!(desc.format.unwrap().codec, "flac");
    }
}
