use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{AudioQuality, ProviderId, Result, SearchQuery, SearchResults, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCapabilities {
    pub search: bool,
    pub streaming: bool,
    pub requires_authentication: bool,
    pub requires_subscription: bool,
    pub experimental: bool,
}

#[derive(Debug, Clone)]
pub struct StreamDescriptor {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub format: Option<crate::AudioFormat>,
    pub advertised_quality: Option<String>,
    pub content_length_bytes: Option<u64>,
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;
    fn capabilities(&self) -> ProviderCapabilities;
    async fn search(&self, query: &SearchQuery) -> Result<SearchResults>;
    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor>;
}
