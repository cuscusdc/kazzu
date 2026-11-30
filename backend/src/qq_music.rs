//! Experimental QQ Music catalogue search using the anonymous web interface.
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::{
    AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result, SearchQuery,
    SearchResults, StreamDescriptor, Track,
};

const SEARCH_URL: &str = "https://c.y.qq.com/soso/fcgi-bin/search_for_qq_cp";

#[derive(Clone)]
pub struct QqMusicProvider {
    client: reqwest::Client,
    endpoint: String,
}

impl QqMusicProvider {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(10))
                .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
                .build()?,
            endpoint: SEARCH_URL.into(),
        })
    }
}

#[derive(Deserialize)]
struct Reply {
    code: i64,
    data: Option<Catalogue>,
}

#[derive(Deserialize)]
struct Catalogue {
    song: Option<Songs>,
}

#[derive(Deserialize)]
struct Songs {
    #[serde(default)]
    list: Vec<Song>,
}

#[derive(Deserialize)]
struct Song {
    songmid: String,
    songname: String,
    albumname: Option<String>,
    interval: Option<u64>,
    #[serde(default)]
    singer: Vec<Singer>,
}

#[derive(Deserialize)]
struct Singer {
    name: String,
}

#[async_trait]
impl Provider for QqMusicProvider {
    fn id(&self) -> ProviderId {
        ProviderId::QqMusic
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
        let limit = query.limit.min(50);
        if text.is_empty() || limit == 0 {
            return Ok(SearchResults::default());
        }
        let response: Reply = self
            .client
            .get(&self.endpoint)
            .header(reqwest::header::REFERER, "https://m.y.qq.com/")
            .query(&[
                ("format", "json"),
                ("w", text),
                ("p", "1"),
                ("n", &limit.to_string()),
                ("g_tk", "5381"),
                ("uin", "0"),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if response.code != 0 {
            return Err(BackendError::Unavailable(format!(
                "QQ Music returned catalogue code {}",
                response.code
            )));
        }
        let tracks = response
            .data
            .and_then(|data| data.song)
            .into_iter()
            .flat_map(|songs| songs.list)
            .filter(|song| !song.songname.trim().is_empty() && !song.songmid.is_empty())
            .take(limit)
            .map(|song| Track {
                provider: self.id(),
                id: song.songmid,
                title: song.songname,
                artists: song.singer.into_iter().map(|singer| singer.name).collect(),
                album: song.albumname.filter(|name| !name.is_empty()),
                isrc: None,
                duration: song.interval.map(Duration::from_secs),
                format: None,
                license_url: None,
            })
            .collect();
        Ok(SearchResults {
            tracks,
            ..Default::default()
        })
    }

    async fn resolve(&self, _track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        Err(BackendError::Unavailable(
            "QQ Music is registered for catalogue search only".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, routing::get};
    use serde_json::json;
    use std::collections::HashMap;

    #[tokio::test]
    async fn queries_and_maps_catalogue() {
        let app = Router::new().route(
            "/",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                assert_eq!(params["w"], "独立 音乐");
                assert_eq!(params["n"], "1");
                Json(json!({"code":0,"data":{"song":{"list":[
                    {"songmid":"a1","songname":"Song","albumname":"Album","interval":198,"singer":[{"name":"Artist"}]},
                    {"songmid":"a2","songname":"Other"}
                ]}}}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = QqMusicProvider {
            client: reqwest::Client::new(),
            endpoint,
        };
        let query = SearchQuery {
            text: "独立 音乐".into(),
            limit: 1,
        };
        let results = provider.search(&query).await.unwrap();
        assert_eq!(results.tracks.len(), 1);
        let track = &results.tracks[0];
        assert_eq!(track.provider, ProviderId::QqMusic);
        assert_eq!(track.artists, ["Artist"]);
        assert_eq!(track.album.as_deref(), Some("Album"));
        assert_eq!(track.duration, Some(Duration::from_secs(198)));
        assert!(!provider.capabilities().streaming);
        server.abort();
    }
}
