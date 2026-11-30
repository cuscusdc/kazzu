//! Experimental NetEase public web endpoints. Availability depends on region and provider access.
//! Protocol reference: MoTeam-cn/Music-Api (Apache-2.0), src/provider/netease.ts.
use crate::{
    AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};
use async_trait::async_trait;
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone)]
pub struct NetEaseProvider {
    client: reqwest::Client,
    base: String,
}
impl NetEaseProvider {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .user_agent(concat!("Kazzu/", env!("CARGO_PKG_VERSION")))
                .build()?,
            base: "https://music.163.com".into(),
        })
    }
    fn request(&self, path: &str) -> reqwest::RequestBuilder {
        self.client
            .get(format!("{}{path}", self.base))
            .header("Referer", "https://music.163.com/")
            .header("Cookie", "os=pc; appver=2.9.7")
    }
}
#[derive(Deserialize)]
struct SearchResponse {
    result: SearchData,
}
#[derive(Deserialize)]
struct SearchData {
    #[serde(default)]
    songs: Vec<Song>,
}
#[derive(Deserialize)]
struct Song {
    id: u64,
    name: String,
    #[serde(default)]
    artists: Vec<Singer>,
    album: Option<SongAlbum>,
    duration: Option<u64>,
}
#[derive(Deserialize)]
struct Singer {
    name: String,
}
#[derive(Deserialize)]
struct SongAlbum {
    name: String,
}
#[derive(Deserialize)]
struct UrlResponse {
    data: Vec<UrlItem>,
}
#[derive(Deserialize)]
struct UrlItem {
    id: u64,
    url: Option<String>,
    fee: Option<u64>,
    #[serde(rename = "freeTrialInfo")]
    free_trial_info: Option<serde_json::Value>,
    br: Option<u64>,
    size: Option<u64>,
    #[serde(rename = "type")]
    codec: Option<String>,
}
#[async_trait]
impl Provider for NetEaseProvider {
    fn id(&self) -> ProviderId {
        ProviderId::NetEase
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
        if text.is_empty() || query.limit == 0 {
            return Ok(SearchResults::default());
        }
        let limit = query.limit.min(100).to_string();
        let value: serde_json::Value = self
            .request("/api/search/get/web")
            .query(&[
                ("s", text),
                ("type", "1"),
                ("offset", "0"),
                ("limit", &limit),
                ("total", "true"),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let data: SearchResponse = serde_json::from_value(value).map_err(|_| BackendError::Unavailable("NetEase search returned an unsupported response; provider may require authentication or be unavailable".into()))?;
        Ok(SearchResults {
            tracks: data
                .result
                .songs
                .into_iter()
                .map(|s| Track {
                    provider: ProviderId::NetEase,
                    id: s.id.to_string(),
                    title: s.name,
                    artists: s.artists.into_iter().map(|a| a.name).collect(),
                    album: s.album.map(|a| a.name),
                    isrc: None,
                    duration: s.duration.map(Duration::from_millis),
                    format: None,
                    license_url: None,
                })
                .collect(),
            ..Default::default()
        })
    }
    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != ProviderId::NetEase {
            return Err(BackendError::Provider(
                "track belongs to another provider".into(),
            ));
        }
        let id: u64 = track
            .id
            .parse()
            .map_err(|_| BackendError::Provider("invalid NetEase track id".into()))?;
        let br = match quality {
            AudioQuality::Low => "128000",
            AudioQuality::High => "320000",
            AudioQuality::Lossless | AudioQuality::Original => "999000",
        };
        let ids = format!("[{id}]");
        let response: UrlResponse = self
            .request("/api/song/enhance/player/url")
            .query(&[("ids", ids.as_str()), ("br", br)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let item = response
            .data
            .into_iter()
            .find(|x| x.id == id)
            .ok_or_else(|| BackendError::Unavailable("NetEase did not return this track".into()))?;
        if item.free_trial_info.is_some() || !matches!(item.fee, Some(0 | 8)) {
            return Err(BackendError::Unavailable(
                "NetEase returned a trial or paid track".into(),
            ));
        }
        let url = item.url.filter(|s| !s.is_empty()).ok_or_else(|| {
            BackendError::Unavailable("NetEase did not provide a playable URL".into())
        })?;
        let parsed =
            reqwest::Url::parse(&url).map_err(|e| BackendError::InvalidUrl(e.to_string()))?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return Err(BackendError::InvalidUrl(
                "NetEase returned a non-HTTP URL".into(),
            ));
        }
        if matches!(quality, AudioQuality::Lossless)
            && !matches!(
                item.codec
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("flac" | "alac" | "wav" | "ape")
            )
        {
            return Err(BackendError::Unavailable(
                "NetEase did not advertise a lossless format".into(),
            ));
        }
        let format = item.codec.map(|codec| AudioFormat {
            codec,
            sample_rate_hz: None,
            bit_depth: None,
            channels: None,
            bitrate_kbps: item.br.and_then(|v| u32::try_from(v / 1000).ok()),
        });
        Ok(StreamDescriptor {
            url,
            headers: vec![],
            format,
            advertised_quality: Some(format!(
                "requested {quality:?}; provider-reported bitrate {} bps",
                item.br.unwrap_or(0)
            )),
            content_length_bytes: item.size.filter(|n| *n > 0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::Query, routing::get};
    use serde_json::json;
    use std::collections::HashMap;
    #[tokio::test]
    async fn searches_resolves_free_track_and_rejects_trials() {
        let app = Router::new()
            .route("/api/search/get/web", get(|| async { Json(json!({"result":{"songs":[{"id":1,"name":"Song","artists":[{"name":"Artist"}],"album":{"name":"Album"},"duration":200000}]}})) }))
            .route("/api/song/enhance/player/url", get(|Query(q): Query<HashMap<String,String>>| async move {
                let trial = q.get("ids").map(String::as_str) == Some("[2]");
                Json(json!({"data":[{"id":if trial {2} else {1},"url":"https://example.org/audio.flac","fee":0,"freeTrialInfo":if trial {json!({"start":0})} else {serde_json::Value::Null},"br":999000,"size":4096,"type":"flac"}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let p = NetEaseProvider {
            client: reqwest::Client::new(),
            base: format!("http://{addr}"),
        };
        let result = p.search(&SearchQuery::new("Song")).await.unwrap();
        let track = &result.tracks[0];
        assert_eq!(track.artists, vec!["Artist"]);
        let stream = p.resolve(track, AudioQuality::Lossless).await.unwrap();
        assert_eq!(stream.format.unwrap().codec, "flac");
        let mut trial = track.clone();
        trial.id = "2".into();
        assert!(p.resolve(&trial, AudioQuality::Original).await.is_err());
        trial.id = "../2".into();
        assert!(p.resolve(&trial, AudioQuality::Original).await.is_err());
        server.abort();
    }
    #[tokio::test]
    async fn unsupported_search_response_is_an_error_not_empty_results() {
        let app = Router::new().route(
            "/api/search/get/web",
            get(|| async { Json(json!({"result":"encrypted"})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let p = NetEaseProvider {
            client: reqwest::Client::new(),
            base: format!("http://{addr}"),
        };
        assert!(matches!(
            p.search(&SearchQuery::new("Song")).await,
            Err(BackendError::Unavailable(_))
        ));
        server.abort();
    }
}
