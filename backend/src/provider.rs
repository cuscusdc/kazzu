use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::fmt;

use crate::{AudioQuality, ProviderId, Result, SearchQuery, SearchResults, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCapabilities {
    pub search: bool,
    pub streaming: bool,
    pub requires_authentication: bool,
    pub requires_subscription: bool,
    pub experimental: bool,
}

#[derive(Clone)]
pub struct StreamDescriptor {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub format: Option<crate::AudioFormat>,
    pub advertised_quality: Option<String>,
    pub content_length_bytes: Option<u64>,
}

pub(crate) fn is_sensitive_header(name: &str) -> bool {
    let lowercase = name.to_ascii_lowercase();
    [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
        "token",
        "key",
        "secret",
        "credential",
        "signature",
    ]
    .iter()
    .any(|marker| lowercase.contains(marker))
}

impl fmt::Debug for StreamDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url = reqwest::Url::parse(&self.url)
            .map(|url| {
                let mut safe = url;
                let _ = safe.set_username("");
                let _ = safe.set_password(None);
                safe.set_query(None);
                safe.set_fragment(None);
                safe.to_string()
            })
            .unwrap_or_else(|_| "<invalid-url>".into());
        let headers = self
            .headers
            .iter()
            .map(|(name, value)| {
                let sensitive = is_sensitive_header(name);
                (
                    name,
                    if sensitive {
                        "<redacted>"
                    } else {
                        value.as_str()
                    },
                )
            })
            .collect::<Vec<_>>();
        f.debug_struct("StreamDescriptor")
            .field("url", &url)
            .field("headers", &headers)
            .field("format", &self.format)
            .field("advertised_quality", &self.advertised_quality)
            .field("content_length_bytes", &self.content_length_bytes)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMetadata {
    pub track: Track,
    pub artwork_url: Option<String>,
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;
    fn capabilities(&self) -> ProviderCapabilities;
    async fn search(&self, query: &SearchQuery) -> Result<SearchResults>;
    /// Search while retaining failures from any independently fetched result
    /// categories. The default preserves the original all-or-nothing contract.
    async fn search_with_failures(
        &self,
        query: &SearchQuery,
    ) -> Result<(SearchResults, Vec<String>)> {
        self.search(query)
            .await
            .map(|results| (results, Vec::new()))
    }
    /// Search for playback candidates using the selected recording's metadata.
    /// Providers with separate title and artist parameters can override this.
    async fn search_for_recording(
        &self,
        _track: &Track,
        query: &SearchQuery,
    ) -> Result<SearchResults> {
        self.search(query).await
    }
    /// Return a source track only when this provider can map the visible
    /// catalogue item directly to the same recording, without text matching.
    fn source_for_catalog_track(&self, _catalog_track: &Track) -> Option<Track> {
        None
    }
    async fn track_metadata(&self, _track: &Track) -> Result<TrackMetadata> {
        Err(crate::BackendError::Unavailable(
            "track metadata lookup is not supported".into(),
        ))
    }
    /// Returns synchronized lyrics in LRC format when the provider supplies them.
    async fn synchronized_lyrics(&self, _track: &Track) -> Result<Option<String>> {
        Ok(None)
    }
    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor>;
}
