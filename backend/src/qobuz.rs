//! Qobuz's official partner catalogue API. This adapter only searches metadata;
//! it does not request playback URLs or implement audio resolution.
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderName, HeaderValue};
use serde::Deserialize;

use crate::{
    Album, Artist, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track, TrackMetadata,
};

const API_BASE: &str = "https://www.qobuz.com/api.json/0.2";

/// Opt-in catalogue client. The integrator supplies the Qobuz-issued App ID;
/// it is attached to requests as a header and is never part of a URL.
#[derive(Clone)]
pub struct QobuzProvider {
    client: reqwest::Client,
    endpoint: String,
    app_id: HeaderValue,
}

impl QobuzProvider {
    /// Create an authenticated catalogue client using the App ID issued to the
    /// integrator by Qobuz. There is intentionally no built-in application ID.
    pub fn new(app_id: impl AsRef<str>) -> Result<Self> {
        Self::with_endpoint(app_id, API_BASE)
    }

    fn with_endpoint(app_id: impl AsRef<str>, endpoint: impl Into<String>) -> Result<Self> {
        let app_id = app_id.as_ref().trim();
        if app_id.is_empty() {
            return Err(BackendError::AuthenticationRequired(
                "Qobuz catalogue requires an App ID issued to the integrator".into(),
            ));
        }
        let mut app_id = HeaderValue::from_str(app_id).map_err(|_| {
            BackendError::AuthenticationRequired("invalid Qobuz App ID header value".into())
        })?;
        app_id.set_sensitive(true);
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            client,
            endpoint: endpoint.into().trim_end_matches('/').to_owned(),
            app_id,
        })
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<T> {
        let header_name = HeaderName::from_static("x-app-id");
        let response = self
            .client
            .get(format!("{}/{path}", self.endpoint))
            .header(header_name, self.app_id.clone())
            .query(params)
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "Qobuz catalogue rate limit reached (HTTP 429)".into(),
            ));
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(BackendError::AuthenticationRequired(
                "Qobuz rejected the configured App ID (HTTP authentication error)".into(),
            ));
        }
        if status == reqwest::StatusCode::BAD_REQUEST {
            let body = response.text().await.unwrap_or_default();
            let lower = body.to_ascii_lowercase();
            if lower.contains("app_id")
                || lower.contains("app id")
                || lower.contains("application id")
            {
                return Err(BackendError::AuthenticationRequired(
                    "Qobuz reported an App ID error in the catalogue request".into(),
                ));
            }
            return Err(BackendError::Provider(
                "Qobuz rejected the catalogue request (HTTP 400)".into(),
            ));
        }
        if !status.is_success() {
            return Err(BackendError::Provider(format!(
                "Qobuz catalogue returned HTTP {status}"
            )));
        }
        response.json().await.map_err(|error| {
            BackendError::Provider(format!(
                "invalid Qobuz catalogue response: {}",
                error.without_url()
            ))
        })
    }
}

#[derive(Deserialize, Default)]
struct SearchReply {
    #[serde(default)]
    tracks: Items<TrackItem>,
    #[serde(default)]
    albums: Items<AlbumItem>,
    #[serde(default)]
    artists: Items<ArtistItem>,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Items<T> {
    #[serde(default)]
    items: Vec<T>,
}

impl<T> Default for Items<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

#[derive(Deserialize)]
struct TrackItem {
    id: u64,
    title: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    duration: Option<u64>,
    #[serde(default)]
    performer: Option<Person>,
    #[serde(default)]
    artists: Vec<Person>,
    #[serde(default)]
    album: Option<AlbumSummary>,
}

#[derive(Deserialize)]
struct AlbumItem {
    id: QobuzAlbumId,
    title: String,
    #[serde(default)]
    artist: Option<Person>,
    #[serde(default)]
    artists: Vec<Person>,
    #[serde(default)]
    image: Option<Artwork>,
}

#[derive(Deserialize)]
struct ArtistItem {
    id: u64,
    name: String,
    #[serde(default)]
    image: Option<Artwork>,
}

#[derive(Deserialize)]
struct Person {
    name: String,
}

#[derive(Deserialize)]
struct AlbumSummary {
    title: String,
    #[serde(default)]
    image: Option<Artwork>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum QobuzAlbumId {
    Text(String),
    Numeric(u64),
}

impl QobuzAlbumId {
    fn into_string(self) -> String {
        match self {
            Self::Text(id) => id,
            Self::Numeric(id) => id.to_string(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Artwork {
    Sizes(ArtworkSizes),
    Url(String),
}

#[derive(Deserialize)]
struct ArtworkSizes {
    #[serde(default)]
    large: Option<String>,
    #[serde(default)]
    medium: Option<String>,
    #[serde(default)]
    small: Option<String>,
}

impl Artwork {
    fn url(self) -> Option<String> {
        match self {
            Self::Sizes(sizes) => sizes.large.or(sizes.medium).or(sizes.small),
            Self::Url(url) => Some(url),
        }
    }

    fn as_url(&self) -> Option<&str> {
        match self {
            Self::Sizes(sizes) => sizes
                .large
                .as_deref()
                .or(sizes.medium.as_deref())
                .or(sizes.small.as_deref()),
            Self::Url(url) => Some(url),
        }
    }
}

fn artists(performer: Option<Person>, others: Vec<Person>) -> Vec<String> {
    if !others.is_empty() {
        others.into_iter().map(|person| person.name).collect()
    } else {
        performer.into_iter().map(|person| person.name).collect()
    }
}

fn map_track(track: TrackItem) -> Track {
    let title = match track.version.filter(|version| !version.trim().is_empty()) {
        Some(version) => {
            let suffix = format!(" ({})", version.trim());
            if track.title.to_lowercase().ends_with(&suffix.to_lowercase()) {
                track.title.clone()
            } else {
                format!("{}{suffix}", track.title)
            }
        }
        None => track.title,
    };
    Track {
        provider: ProviderId::Qobuz,
        id: track.id.to_string(),
        title,
        artists: artists(track.performer, track.artists),
        album: track.album.map(|album| album.title),
        isrc: track.isrc,
        duration: track.duration.map(Duration::from_secs),
        format: None,
        license_url: None,
    }
}

#[async_trait]
impl Provider for QobuzProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Qobuz
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: false,
            requires_authentication: true,
            requires_subscription: false,
            experimental: true,
        }
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        let text = query.text.trim();
        let limit = query.limit.min(50);
        if text.is_empty() || limit == 0 {
            return Ok(SearchResults::default());
        }
        let limit = limit.to_string();
        let reply: SearchReply = self
            .get("catalog/search", &[("query", text), ("limit", &limit)])
            .await?;

        Ok(SearchResults {
            tracks: reply
                .tracks
                .items
                .into_iter()
                .take(query.limit.min(50))
                .map(map_track)
                .collect(),
            albums: reply
                .albums
                .items
                .into_iter()
                .take(query.limit.min(50))
                .map(|album| Album {
                    provider: ProviderId::Qobuz,
                    id: album.id.into_string(),
                    title: album.title,
                    artists: artists(album.artist, album.artists),
                    artwork_url: album.image.and_then(Artwork::url),
                })
                .collect(),
            artists: reply
                .artists
                .items
                .into_iter()
                .take(query.limit.min(50))
                .map(|artist| Artist {
                    provider: ProviderId::Qobuz,
                    id: artist.id.to_string(),
                    name: artist.name,
                    artwork_url: artist.image.and_then(Artwork::url),
                })
                .collect(),
        })
    }

    async fn track_metadata(&self, track: &Track) -> Result<TrackMetadata> {
        if track.provider != ProviderId::Qobuz {
            return Err(BackendError::Unavailable(
                "Qobuz metadata lookup requires a Qobuz track".into(),
            ));
        }
        let id = track.id.trim();
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(BackendError::Provider("invalid Qobuz track ID".into()));
        }
        let item: TrackDetail = self.get("track/get", &[("track_id", id)]).await?;
        if item.id.to_string() != id {
            return Err(BackendError::Provider(
                "Qobuz returned metadata for a different track ID".into(),
            ));
        }
        let artwork_url = item
            .album
            .as_ref()
            .and_then(|album| album.image.as_ref())
            .and_then(Artwork::as_url)
            .map(str::to_owned)
            .or_else(|| {
                item.image
                    .as_ref()
                    .and_then(Artwork::as_url)
                    .map(str::to_owned)
            });
        let mapped = map_track(TrackItem {
            id: item.id,
            title: item.title,
            version: item.version,
            isrc: item.isrc,
            duration: item.duration,
            performer: item.performer,
            artists: item.artists,
            album: item.album,
        });
        Ok(TrackMetadata {
            track: mapped,
            artwork_url,
        })
    }

    async fn resolve(&self, _track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        Err(BackendError::Unavailable(
            "Qobuz adapter provides official catalogue metadata only".into(),
        ))
    }
}

#[derive(Deserialize)]
struct TrackDetail {
    id: u64,
    title: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    isrc: Option<String>,
    #[serde(default)]
    duration: Option<u64>,
    #[serde(default)]
    performer: Option<Person>,
    #[serde(default)]
    artists: Vec<Person>,
    #[serde(default)]
    album: Option<AlbumSummary>,
    #[serde(default)]
    image: Option<Artwork>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, http::HeaderMap, routing::get};
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc};

    fn catalog() -> Router {
        Router::new().route(
            "/api.json/0.2/catalog/search",
            get(|headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                assert_eq!(headers.get("x-app-id").unwrap(), "integrator-app-id");
                assert_eq!(params["query"], "Björk & strings");
                assert_eq!(params["limit"], "1");
                assert!(!params.contains_key("app_id"));
                Json(json!({
                    "tracks":{"items":[{"id":17,"title":"Song","version":"Live","isrc":"ISRC1","duration":188,"performer":{"name":"Artist"},"album":{"title":"Record","image":{"large":"https://img.test/track-album.jpg"}}}]},
                    "albums":{"items":[{"id":"UPC-00022","title":"Record","artist":{"name":"Artist"},"image":{"large":"https://img.test/large.jpg"}}]},
                    "artists":{"items":[{"id":3,"name":"Artist","image":"https://img.test/artist.jpg"}]}
                }))
            }),
        )
        .route(
            "/api.json/0.2/track/get",
            get(|headers: HeaderMap, Query(params): Query<HashMap<String, String>>| async move {
                assert_eq!(headers.get("x-app-id").unwrap(), "integrator-app-id");
                assert_eq!(params["track_id"], "17");
                assert!(!params.contains_key("app_id"));
            Json(json!({"id":17,"title":"Song","version":"Live","isrc":"ISRC1","duration":188,"performer":{"name":"Artist"},"album":{"title":"Record","image":{"large":"https://img.test/cover.jpg"}}}))
            }),
        )
    }

    #[tokio::test]
    async fn qobuz_catalog_works_through_registry_and_supports_id_lookup() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api.json/0.2", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, catalog()).await.unwrap() });
        let provider = QobuzProvider::with_endpoint("integrator-app-id", endpoint).unwrap();
        let mut registry = crate::ProviderRegistry::new();
        registry.register(Arc::new(provider));
        let report = registry
            .search(&SearchQuery {
                text: "Björk & strings".into(),
                limit: 1,
            })
            .await;
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(report.results.tracks.len(), 1);
        assert_eq!(report.results.tracks[0].title, "Song (Live)");
        assert_eq!(report.results.albums[0].id, "UPC-00022");
        assert_eq!(
            report.results.albums[0].artwork_url.as_deref(),
            Some("https://img.test/large.jpg")
        );
        assert_eq!(
            report.results.artists[0].artwork_url.as_deref(),
            Some("https://img.test/artist.jpg")
        );
        let provider = registry.provider(ProviderId::Qobuz).unwrap();
        let metadata = provider
            .track_metadata(&report.results.tracks[0])
            .await
            .unwrap();
        assert_eq!(
            metadata.artwork_url.as_deref(),
            Some("https://img.test/cover.jpg")
        );
        assert!(!provider.capabilities().streaming);
        assert!(
            provider
                .resolve(&metadata.track, AudioQuality::Lossless)
                .await
                .is_err()
        );
        server.abort();
    }

    #[tokio::test]
    async fn refuses_missing_app_id_and_foreign_or_malformed_track_ids() {
        assert!(QobuzProvider::new(" ").is_err());
        let provider =
            QobuzProvider::with_endpoint("integrator-app-id", "http://localhost").unwrap();
        let mut track = Track {
            provider: ProviderId::Deezer,
            id: "17".into(),
            title: "Song".into(),
            artists: vec![],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: None,
        };
        assert!(provider.track_metadata(&track).await.is_err());
        track.provider = ProviderId::Qobuz;
        track.id = "17/extra".into();
        assert!(provider.track_metadata(&track).await.is_err());
    }

    #[tokio::test]
    async fn empty_search_is_local_and_http_errors_do_not_echo_app_id() {
        use axum::http::StatusCode;
        let app = Router::new().route(
            "/api.json/0.2/catalog/search",
            get(|| async { (StatusCode::BAD_REQUEST, "invalid App ID") }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api.json/0.2", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let app_id = "private-test-app-id";
        let provider = QobuzProvider::with_endpoint(app_id, endpoint).unwrap();
        assert_eq!(
            provider.search(&SearchQuery::new(" ")).await.unwrap(),
            SearchResults::default()
        );
        let error = provider
            .search(&SearchQuery::new("query"))
            .await
            .unwrap_err();
        assert!(!error.to_string().contains(app_id));
        server.abort();
    }

    #[tokio::test]
    async fn lookup_rejects_response_for_another_track_id() {
        let app = Router::new().route(
            "/api.json/0.2/track/get",
            get(|| async { Json(json!({"id":18,"title":"Other"})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api.json/0.2", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = QobuzProvider::with_endpoint("integrator-app-id", endpoint).unwrap();
        let track = Track {
            provider: ProviderId::Qobuz,
            id: "17".into(),
            title: "Song".into(),
            artists: vec![],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: None,
        };
        assert!(provider.track_metadata(&track).await.is_err());
        server.abort();
    }
}
