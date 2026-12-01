//! Standalone in-process streaming backend. This crate does not depend on the
//! desktop app, its UI toolkit, or the existing app-specific backend crates.

mod bilibili;
mod cache;
mod deezer;
mod error;
mod flac;
mod internet_archive;
mod matching;
mod model;
mod monochrome;
mod muzo_data;
mod netease;
mod playback;
mod provider;
mod qobuz;
mod qobuz_mirror;
mod qq_music;
mod registry;
mod spotify_soloist;
mod streaming;
mod tidal_hifi;
mod ytmusic;

pub use bilibili::BilibiliProvider;
pub use cache::MetadataCache;
pub use deezer::DeezerProvider;
pub use error::{BackendError, Result};
pub use internet_archive::InternetArchiveProvider;
pub use matching::{group_equivalent_tracks, same_recording};
pub use model::{
    Album, Artist, AudioFormat, AudioQuality, ProviderId, SearchQuery, SearchResults, Track,
};
pub use monochrome::MonochromeProvider;
pub use muzo_data::MuzoDataProvider;
pub use netease::NetEaseProvider;
pub use playback::{AudioPlayer, PlaybackStatus, decode_stream};
pub use provider::{Provider, ProviderCapabilities, StreamDescriptor, TrackMetadata};
pub use qobuz::QobuzProvider;
pub use qobuz_mirror::QobuzMirrorProvider;
pub use qq_music::QqMusicProvider;
pub use registry::{
    OpenedStream, ProviderFailure, ProviderInfo, ProviderRegistry, ProviderStatus, SearchReport,
    SourceLookupReport, TrackSources, YouTubeMusicSearchReport,
};
pub use spotify_soloist::{
    CoverImage, EntityDecorations, EntityIdentity, EntityPlayback, PlaybackOptions,
    PlaybackPosition, PlaybackState, PlaybackStatus as SoloistPlaybackStatus, QueueEntry,
    QueueState, RelatedEntity, SoloistConfig, SoloistConnection, SoloistEntity, SoloistEvent,
    VisualIdentity,
};
pub use streaming::{AudioBody, StreamingClient};
pub use tidal_hifi::TidalHifiProvider;
pub use ytmusic::YouTubeMusicProvider;
