//! Experimental NetEase public web endpoints. Availability depends on region and provider access.
//! Protocol reference: MoTeam-cn/Music-Api (Apache-2.0), src/provider/netease.ts.
use crate::{
    Album, Artist, AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities,
    ProviderId, Result, SearchQuery, SearchResults, StreamDescriptor, Track, TrackMetadata,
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
    }

    async fn search_kind(&self, text: &str, limit: usize, kind: u16) -> Result<Option<SearchData>> {
        let response: SearchResponse = self
            .request("/api/search/get")
            .query(&[
                ("s", text),
                ("type", &kind.to_string()),
                ("limit", &limit.to_string()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(|error| {
                if error.is_decode() {
                    BackendError::Unavailable(
                        "NetEase returned an unsupported search response".into(),
                    )
                } else {
                    error.into()
                }
            })?;
        check_code(response.code)?;
        Ok(response.result)
    }
}

fn check_code(code: u16) -> Result<()> {
    match code {
        200 => Ok(()),
        301 | 401 => Err(BackendError::AuthenticationRequired("NetEase".into())),
        _ => Err(BackendError::Unavailable(format!(
            "NetEase returned code {code}"
        ))),
    }
}

fn track_id(track: &Track) -> Result<u64> {
    if track.provider != ProviderId::NetEase {
        return Err(BackendError::Provider(
            "track belongs to another provider".into(),
        ));
    }
    track
        .id
        .parse()
        .map_err(|_| BackendError::Provider("invalid NetEase track id".into()))
}

#[derive(Deserialize)]
struct SearchResponse {
    code: u16,
    result: Option<SearchData>,
}
#[derive(Deserialize, Default)]
struct SearchData {
    #[serde(default)]
    songs: Vec<Song>,
    #[serde(default)]
    albums: Vec<Record>,
    #[serde(default)]
    artists: Vec<Singer>,
}
#[derive(Deserialize)]
struct Song {
    id: u64,
    name: String,
    #[serde(default)]
    artists: Vec<Singer>,
    album: Option<Record>,
    duration: Option<u64>,
}
impl Song {
    fn into_track(self) -> Track {
        Track {
            provider: ProviderId::NetEase,
            id: self.id.to_string(),
            title: self.name,
            artists: self.artists.into_iter().map(|artist| artist.name).collect(),
            album: self.album.map(|album| album.name),
            isrc: None,
            duration: self.duration.map(Duration::from_millis),
            format: None,
            license_url: None,
        }
    }
}
#[derive(Deserialize)]
struct Singer {
    id: Option<u64>,
    name: String,
    #[serde(rename = "picUrl")]
    picture: Option<String>,
}
#[derive(Deserialize)]
struct Record {
    id: Option<u64>,
    name: String,
    #[serde(default)]
    artists: Vec<Singer>,
    artist: Option<Singer>,
    #[serde(rename = "picUrl")]
    picture: Option<String>,
}
#[derive(Deserialize)]
struct DetailResponse {
    code: u16,
    #[serde(default)]
    songs: Vec<Song>,
}
#[derive(Deserialize)]
struct LyricsResponse {
    code: u16,
    lrc: Option<LyricText>,
}
#[derive(Deserialize)]
struct LyricText {
    lyric: Option<String>,
}
#[derive(Deserialize)]
struct UrlResponse {
    code: u16,
    data: Vec<UrlItem>,
}
#[derive(Deserialize)]
struct UrlItem {
    code: u16,
    time: Option<u64>,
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
        let limit = query.limit.min(50);
        let (tracks, albums, artists) = tokio::try_join!(
            self.search_kind(text, limit, 1),
            self.search_kind(text, limit, 10),
            self.search_kind(text, limit, 100),
        )?;
        Ok(SearchResults {
            tracks: tracks
                .unwrap_or_default()
                .songs
                .into_iter()
                .take(limit)
                .map(Song::into_track)
                .collect(),
            albums: albums
                .unwrap_or_default()
                .albums
                .into_iter()
                .filter_map(|album| {
                    Some(Album {
                        provider: self.id(),
                        id: album.id?.to_string(),
                        title: album.name,
                        artists: if album.artists.is_empty() {
                            album.artist.into_iter().map(|artist| artist.name).collect()
                        } else {
                            album
                                .artists
                                .into_iter()
                                .map(|artist| artist.name)
                                .collect()
                        },
                        artwork_url: album.picture.and_then(cdn_url),
                    })
                })
                .take(limit)
                .collect(),
            artists: artists
                .unwrap_or_default()
                .artists
                .into_iter()
                .filter_map(|artist| {
                    Some(Artist {
                        provider: self.id(),
                        id: artist.id?.to_string(),
                        name: artist.name,
                        artwork_url: artist.picture.and_then(cdn_url),
                    })
                })
                .take(limit)
                .collect(),
        })
    }

    async fn track_metadata(&self, track: &Track) -> Result<TrackMetadata> {
        let id = track_id(track)?;
        let response: DetailResponse = self
            .request("/api/song/detail")
            .query(&[("ids", format!("[{id}]"))])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        check_code(response.code)?;
        let song = response
            .songs
            .into_iter()
            .find(|song| song.id == id)
            .ok_or_else(|| BackendError::Unavailable("NetEase track not found".into()))?;
        let artwork_url = song
            .album
            .as_ref()
            .and_then(|album| album.picture.clone())
            .and_then(cdn_url);
        Ok(TrackMetadata {
            track: song.into_track(),
            artwork_url,
        })
    }

    async fn synchronized_lyrics(&self, track: &Track) -> Result<Option<String>> {
        let id = track_id(track)?.to_string();
        let response: LyricsResponse = self
            .request("/api/song/lyric")
            .query(&[("id", id.as_str()), ("lv", "-1")])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        check_code(response.code)?;
        Ok(response.lrc.and_then(|entry| entry.lyric).filter(|text| {
            text.lines().any(|line| {
                line.trim_start()
                    .strip_prefix('[')
                    .is_some_and(|timestamp| {
                        timestamp
                            .split_once(':')
                            .is_some_and(|(minutes, _)| minutes.parse::<u32>().is_ok())
                    })
            })
        }))
    }

    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor> {
        let id = track_id(track)?;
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
        check_code(response.code)?;
        let item = response
            .data
            .into_iter()
            .find(|x| x.id == id)
            .ok_or_else(|| BackendError::Unavailable("NetEase did not return this track".into()))?;
        check_code(item.code)?;
        if item.free_trial_info.is_some() || !matches!(item.fee, Some(0 | 8)) {
            return Err(BackendError::Unavailable(
                "NetEase returned a trial or paid track".into(),
            ));
        }
        if let (Some(expected), Some(actual)) = (track.duration, item.time)
            && expected.abs_diff(Duration::from_millis(actual)) > Duration::from_secs(2)
        {
            return Err(BackendError::Unavailable(
                "NetEase audio duration differs from the recording".into(),
            ));
        }
        let url = item.url.and_then(cdn_url).ok_or_else(|| {
            BackendError::Unavailable("NetEase did not provide a playable HTTPS URL".into())
        })?;
        if matches!(quality, AudioQuality::Lossless)
            && !matches!(
                item.codec
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("flac" | "alac" | "wav")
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

/// NetEase often returns HTTP URLs even when the same CDN supports HTTPS.
fn cdn_url(value: String) -> Option<String> {
    let mut url = reqwest::Url::parse(&value).ok()?;
    let host = url.host_str()?;
    if !host.ends_with(".music.126.net")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    match url.scheme() {
        "http" => url.set_scheme("https").ok()?,
        "https" => (),
        _ => return None,
    }
    Some(url.into())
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
            .route("/api/search/get", get(|| async { Json(json!({"code":200,"result":{"songs":[{"id":1,"name":"Song","artists":[{"name":"Artist"}],"album":{"name":"Album"},"duration":200000}]}})) }))
            .route("/api/song/enhance/player/url", get(|Query(q): Query<HashMap<String,String>>| async move {
                let trial = q.get("ids").map(String::as_str) == Some("[2]");
                Json(json!({"code":200,"data":[{"code":200,"id":if trial {2} else {1},"url":"http://m701.music.126.net/audio.flac","fee":0,"freeTrialInfo":if trial {json!({"start":0})} else {serde_json::Value::Null},"br":999000,"size":4096,"type":"flac"}]}))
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
            "/api/search/get",
            get(|| async { Json(json!({"code":200,"result":"encrypted"})) }),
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
