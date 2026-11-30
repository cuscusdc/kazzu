//! Deezer public catalogue search. Full-track playback is not provided by this API.
use crate::{
    Album, Artist, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};
use async_trait::async_trait;
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone)]
pub struct DeezerProvider {
    client: reqwest::Client,
    base: String,
}
impl DeezerProvider {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
                .build()?,
            base: "https://api.deezer.com".into(),
        })
    }
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        kind: &str,
        text: &str,
        limit: usize,
    ) -> Result<Response<T>> {
        let value: serde_json::Value = self
            .client
            .get(format!("{}/search/{kind}", self.base))
            .query(&[("q", text), ("limit", &limit.to_string())])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if let Some(error) = value.get("error") {
            return Err(BackendError::Provider(format!("Deezer: {error}")));
        }
        serde_json::from_value(value)
            .map_err(|e| BackendError::Provider(format!("invalid Deezer response: {e}")))
    }
}
#[derive(Deserialize)]
struct Response<T> {
    data: Vec<T>,
}
#[derive(Deserialize)]
struct Person {
    id: u64,
    name: String,
    picture_medium: Option<String>,
}
#[derive(Deserialize)]
struct Record {
    id: u64,
    title: String,
    artist: Person,
    cover_medium: Option<String>,
}
#[derive(Deserialize)]
struct AlbumSummary {
    title: String,
}
#[derive(Deserialize)]
struct Song {
    id: u64,
    title: String,
    artist: Person,
    album: AlbumSummary,
    duration: Option<u64>,
    isrc: Option<String>,
}
#[async_trait]
impl Provider for DeezerProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Deezer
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
        let text = query.text.trim();
        if text.is_empty() || query.limit == 0 {
            return Ok(SearchResults::default());
        }
        let limit = query.limit.min(100);
        let (songs, albums, artists) = tokio::try_join!(
            self.get::<Song>("track", text, limit),
            self.get::<Record>("album", text, limit),
            self.get::<Person>("artist", text, limit)
        )?;
        Ok(SearchResults {
            tracks: songs
                .data
                .into_iter()
                .map(|s| Track {
                    provider: ProviderId::Deezer,
                    id: s.id.to_string(),
                    title: s.title,
                    artists: vec![s.artist.name],
                    album: Some(s.album.title),
                    isrc: s.isrc,
                    duration: s.duration.map(Duration::from_secs),
                    format: None,
                    license_url: None,
                })
                .collect(),
            albums: albums
                .data
                .into_iter()
                .map(|a| Album {
                    provider: ProviderId::Deezer,
                    id: a.id.to_string(),
                    title: a.title,
                    artists: vec![a.artist.name],
                    artwork_url: a.cover_medium,
                })
                .collect(),
            artists: artists
                .data
                .into_iter()
                .map(|a| Artist {
                    provider: ProviderId::Deezer,
                    id: a.id.to_string(),
                    name: a.name,
                    artwork_url: a.picture_medium,
                })
                .collect(),
        })
    }
    async fn resolve(&self, _track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        Err(BackendError::Unavailable(
            "Deezer full-track playback is not available through this adapter".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::get};
    use serde_json::json;

    #[tokio::test]
    async fn searches_catalogue_and_rejects_full_playback() {
        let app = Router::new()
            .route("/search/track", get(|| async { Json(json!({"data":[{"id":1,"title":"Song","duration":200,"isrc":"XX1234567890","artist":{"id":2,"name":"Artist"},"album":{"id":3,"title":"Album"}}]})) }))
            .route("/search/album", get(|| async { Json(json!({"data":[{"id":3,"title":"Album","artist":{"id":2,"name":"Artist"},"cover_medium":"https://example.org/cover.jpg"}]})) }))
            .route("/search/artist", get(|| async { Json(json!({"data":[{"id":2,"name":"Artist"}]})) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = DeezerProvider {
            client: reqwest::Client::new(),
            base: format!("http://{addr}"),
        };
        let result = provider.search(&SearchQuery::new("Song")).await.unwrap();
        assert_eq!(result.tracks[0].title, "Song");
        assert_eq!(result.tracks[0].isrc.as_deref(), Some("XX1234567890"));
        assert_eq!(
            result.albums[0].artwork_url.as_deref(),
            Some("https://example.org/cover.jpg")
        );
        assert_eq!(result.artists[0].name, "Artist");
        assert!(
            provider
                .resolve(&result.tracks[0], AudioQuality::Original)
                .await
                .is_err()
        );
        server.abort();
    }
}
