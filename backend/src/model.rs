use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    InternetArchive,
    Spotify,
    Tidal,
    Qobuz,
    Deezer,
    AmazonMusic,
    AppleMusic,
    NetEase,
    QqMusic,
    KuGou,
    Kuwo,
    Migu,
    Joox,
    Bilibili,
    MuzoData,
    YouTubeMusic,
    Monochrome,
}

impl ProviderId {
    /// Every provider slot currently tracked by the standalone backend.
    pub const ALL: [Self; 17] = [
        Self::InternetArchive,
        Self::Spotify,
        Self::Tidal,
        Self::Qobuz,
        Self::Deezer,
        Self::AmazonMusic,
        Self::AppleMusic,
        Self::NetEase,
        Self::QqMusic,
        Self::KuGou,
        Self::Kuwo,
        Self::Migu,
        Self::Joox,
        Self::Bilibili,
        Self::MuzoData,
        Self::YouTubeMusic,
        Self::Monochrome,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub provider: ProviderId,
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub isrc: Option<String>,
    pub duration: Option<Duration>,
    pub format: Option<AudioFormat>,
    /// Provider-declared license for this recording; never inferred by the client.
    pub license_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    pub provider: ProviderId,
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub artwork_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub provider: ProviderId,
    pub id: String,
    pub name: String,
    pub artwork_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub limit: usize,
}

impl SearchQuery {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            limit: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioQuality {
    Original,
    Lossless,
    High,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub codec: String,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u16>,
    pub bitrate_kbps: Option<u32>,
}
