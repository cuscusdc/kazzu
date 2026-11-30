//! Experimental anonymous access to Bilibili's audio pages by audio ID.
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track, TrackMetadata,
};

const API: &str = "https://api.bilibili.com/audio/music-service-c/web";
const USER_AGENT: &str = concat!("Kazzu/", env!("CARGO_PKG_VERSION"));
const REFERER: &str = "https://www.bilibili.com/";

#[derive(Clone)]
pub struct BilibiliProvider {
    client: reqwest::Client,
    base: String,
}

impl BilibiliProvider {
    pub fn new() -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(10))
                .user_agent(USER_AGENT)
                .build()?,
            base: API.into(),
        })
    }

    /// Look up the numeric ID from a public Bilibili audio page (/audio/au<ID>).
    pub async fn audio_metadata(&self, id: u64) -> Result<TrackMetadata> {
        let info: AudioInfo = self.get("song/info", id).await?;
        if info.id != id {
            return Err(BackendError::Provider("Bilibili audio ID mismatch".into()));
        }
        Ok(TrackMetadata {
            track: Track {
                provider: self.id(),
                id: id.to_string(),
                title: info.title,
                artists: info
                    .author
                    .filter(|name| !name.trim().is_empty())
                    .into_iter()
                    .collect(),
                album: None,
                isrc: None,
                duration: info.duration.map(Duration::from_secs),
                format: None,
                license_url: None,
            },
            artwork_url: info.cover.and_then(|url| provider_url(&url, "hdslb.com")),
        })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, id: u64) -> Result<T> {
        let response: Reply<T> = self
            .client
            .get(format!("{}/{path}", self.base))
            .header(reqwest::header::REFERER, REFERER)
            .query(&[("sid", id)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        match (response.code, response.data) {
            (0, Some(data)) => Ok(data),
            (code, _) => Err(BackendError::Unavailable(format!(
                "Bilibili did not return audio data (code {code})"
            ))),
        }
    }
}

fn provider_url(value: &str, domain: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(value).ok()?;
    let host = url.host_str()?;
    if (host != domain
        && !host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.')))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    match url.scheme() {
        "http" => url.set_scheme("https").ok()?,
        "https" => {}
        _ => return None,
    }
    Some(url.into())
}

fn track_id(track: &Track) -> Result<u64> {
    if track.provider != ProviderId::Bilibili {
        return Err(BackendError::Provider(
            "track belongs to another provider".into(),
        ));
    }
    track
        .id
        .parse()
        .map_err(|_| BackendError::Provider("invalid Bilibili audio ID".into()))
}

#[derive(Deserialize)]
struct Reply<T> {
    code: i64,
    data: Option<T>,
}

#[derive(Deserialize)]
struct AudioInfo {
    id: u64,
    title: String,
    author: Option<String>,
    duration: Option<u64>,
    cover: Option<String>,
}

#[derive(Deserialize)]
struct AudioUrl {
    sid: u64,
    #[serde(rename = "type")]
    quality: i64,
    size: u64,
    cdns: Vec<String>,
}

#[async_trait]
impl Provider for BilibiliProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Bilibili
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: false,
            streaming: true,
            requires_authentication: false,
            requires_subscription: false,
            experimental: true,
        }
    }

    async fn search(&self, _query: &SearchQuery) -> Result<SearchResults> {
        Err(BackendError::Unavailable(
            "Bilibili audio lookup requires a numeric audio ID".into(),
        ))
    }

    async fn track_metadata(&self, track: &Track) -> Result<TrackMetadata> {
        self.audio_metadata(track_id(track)?).await
    }

    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor> {
        let id = track_id(track)?;
        if matches!(quality, AudioQuality::Lossless) {
            return Err(BackendError::Unavailable(
                "Bilibili's anonymous web audio is not lossless".into(),
            ));
        }
        let data: AudioUrl = self.get("url", id).await?;
        if data.sid != id || data.quality != 1 || data.size == 0 {
            return Err(BackendError::Unavailable(
                "Bilibili did not offer a complete web audio stream".into(),
            ));
        }
        let url = data
            .cdns
            .iter()
            .find_map(|url| provider_url(url, "bilivideo.com"))
            .ok_or_else(|| {
                BackendError::Unavailable("Bilibili did not provide a supported audio URL".into())
            })?;
        Ok(StreamDescriptor {
            url,
            headers: vec![
                ("referer".into(), REFERER.into()),
                ("user-agent".into(), USER_AGENT.into()),
            ],
            format: Some(AudioFormat {
                codec: "aac".into(),
                sample_rate_hz: None,
                bit_depth: None,
                channels: None,
                bitrate_kbps: Some(192),
            }),
            advertised_quality: Some("Bilibili web audio (192 kbps advertised)".into()),
            content_length_bytes: Some(data.size),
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
    async fn resolves_full_audio_by_id_and_rejects_previews() {
        let app = Router::new()
            .route("/song/info", get(|| async {
                Json(json!({"code":0,"data":{"id":17,"title":"Song","author":"Artist","duration":135,"cover":"http://i0.hdslb.com/example.jpg"}}))
            }))
            .route("/url", get(|Query(query): Query<HashMap<String, u64>>| async move {
                let id = query["sid"];
                let (quality, size) = if id == 17 { (1, 3_240_000) } else { (-1, 0) };
                Json(json!({"code":0,"data":{"sid":id,"type":quality,"size":size,"cdns":[
                    "https://notbilivideo.com/invalid.m4a",
                    "https://example.bilivideo.com/audio.m4a"
                ]}}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = BilibiliProvider {
            base: format!("http://{}", listener.local_addr().unwrap()),
            client: reqwest::Client::new(),
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let metadata = provider.audio_metadata(17).await.unwrap();
        assert_eq!(
            metadata.artwork_url.as_deref(),
            Some("https://i0.hdslb.com/example.jpg")
        );
        assert_eq!(metadata.track.duration, Some(Duration::from_secs(135)));
        let mut track = metadata.track;
        let stream = provider
            .resolve(&track, AudioQuality::Original)
            .await
            .unwrap();
        assert_eq!(stream.url, "https://example.bilivideo.com/audio.m4a");
        assert_eq!(stream.content_length_bytes, Some(3_240_000));
        assert!(
            provider
                .resolve(&track, AudioQuality::Lossless)
                .await
                .is_err()
        );
        track.id = "18".into();
        assert!(
            provider
                .resolve(&track, AudioQuality::Original)
                .await
                .is_err()
        );
        server.abort();
    }
}
