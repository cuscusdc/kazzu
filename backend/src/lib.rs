//! Standalone in-process streaming backend. This crate does not depend on the
//! desktop app, its UI toolkit, or the existing app-specific backend crates.

mod error;
mod model;
mod provider;
mod registry;
mod streaming;

pub use error::{BackendError, Result};
pub use model::{
    Album, Artist, AudioFormat, AudioQuality, ProviderId, SearchQuery, SearchResults, Track,
};
pub use provider::{Provider, ProviderCapabilities, StreamDescriptor};
pub use registry::{ProviderFailure, ProviderInfo, ProviderRegistry, ProviderStatus, SearchReport};
pub use streaming::{AudioBody, StreamingClient};
