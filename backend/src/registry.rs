use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

static NEXT_CACHE_SCOPE: AtomicU64 = AtomicU64::new(1);
fn next_scope() -> u64 {
    NEXT_CACHE_SCOPE.fetch_add(1, Ordering::Relaxed)
}

use futures_util::stream::{self, StreamExt};
use tokio::time::timeout;

use crate::{
    DeezerProvider, InternetArchiveProvider, Provider, ProviderId, Result, SearchQuery,
    SearchResults,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderStatus {
    Experimental,
    Disabled,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInfo {
    pub id: ProviderId,
    pub status: ProviderStatus,
    pub capabilities: Option<crate::ProviderCapabilities>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderFailure {
    pub provider: ProviderId,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchReport {
    pub results: SearchResults,
    pub failures: Vec<ProviderFailure>,
}

#[derive(Clone)]
pub struct ProviderRegistry {
    providers: BTreeMap<ProviderId, Arc<dyn Provider>>,
    cache_scope: u64,
    concurrency: usize,
    provider_timeout: Duration,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self {
            providers: BTreeMap::new(),
            cache_scope: next_scope(),
            concurrency: 4,
            provider_timeout: Duration::from_secs(10),
        }
    }

    /// Creates a registry with the verified public Internet Archive adapter.
    pub fn with_internet_archive() -> Result<Self> {
        let mut registry = Self::new();
        registry.register(Arc::new(InternetArchiveProvider::new()?));
        Ok(registry)
    }

    /// Public catalogue sources; Deezer supports search only and is experimental.
    pub fn with_public_catalogs() -> Result<Self> {
        let mut registry = Self::with_internet_archive()?;
        registry.register(Arc::new(DeezerProvider::new()?));
        Ok(registry)
    }

    pub fn with_limits(mut self, concurrency: usize, provider_timeout: Duration) -> Self {
        self.concurrency = concurrency.max(1);
        self.provider_timeout = provider_timeout.max(Duration::from_millis(1));
        self
    }

    pub fn register(&mut self, provider: Arc<dyn Provider>) -> Option<Arc<dyn Provider>> {
        self.cache_scope = next_scope();
        self.providers.insert(provider.id(), provider)
    }

    pub fn provider(&self, id: ProviderId) -> Option<&Arc<dyn Provider>> {
        self.providers.get(&id)
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        ProviderId::ALL
            .iter()
            .map(|id| match self.providers.get(id) {
                Some(provider) => ProviderInfo {
                    id: *id,
                    status: if provider.capabilities().experimental {
                        ProviderStatus::Experimental
                    } else {
                        ProviderStatus::Ready
                    },
                    capabilities: Some(provider.capabilities()),
                },
                None => ProviderInfo {
                    id: *id,
                    status: ProviderStatus::Disabled,
                    capabilities: None,
                },
            })
            .collect()
    }

    /// Resolve equivalent candidates in the caller's preference order. A failure
    /// from one provider never permits substitution of a different recording.
    pub async fn resolve_with_fallback(
        &self,
        original: &crate::Track,
        candidates: &[crate::Track],
        quality: crate::AudioQuality,
    ) -> Result<crate::StreamDescriptor> {
        for candidate in std::iter::once(original).chain(candidates.iter()) {
            if candidate != original && !crate::same_recording(original, candidate) {
                continue;
            }
            let Some(provider) = self.providers.get(&candidate.provider) else {
                continue;
            };
            if !provider.capabilities().streaming {
                continue;
            }
            if let Ok(Ok(stream)) = timeout(
                self.provider_timeout,
                provider.resolve(candidate, quality.clone()),
            )
            .await
            {
                return Ok(stream);
            }
        }
        Err(crate::BackendError::Unavailable(
            "no equivalent playable source could be resolved".into(),
        ))
    }

    /// Search with an explicitly supplied bounded cache. Failed searches are not cached.
    pub async fn search_cached(
        &self,
        query: &SearchQuery,
        cache: &crate::MetadataCache,
    ) -> SearchReport {
        if let Some(result) = cache.get(self.cache_scope, query) {
            return result;
        }
        let result = self.search(query).await;
        cache.insert(self.cache_scope, query.clone(), result.clone());
        result
    }

    pub async fn search(&self, query: &SearchQuery) -> SearchReport {
        let limit = self.provider_timeout;
        let mut outcomes = stream::iter(
            self.providers
                .values()
                .filter(|p| p.capabilities().search)
                .cloned(),
        )
        .map(|provider| {
            let query = query.clone();
            async move {
                let id = provider.id();
                (id, timeout(limit, provider.search(&query)).await)
            }
        })
        .buffer_unordered(self.concurrency)
        .collect::<Vec<_>>()
        .await;
        outcomes.sort_by_key(|(id, _)| *id);
        let mut report = SearchReport::default();
        for (id, outcome) in outcomes {
            match outcome {
                Ok(Ok(mut results)) => {
                    report.results.tracks.append(&mut results.tracks);
                    report.results.albums.append(&mut results.albums);
                    report.results.artists.append(&mut results.artists);
                }
                Ok(Err(error)) => report.failures.push(ProviderFailure {
                    provider: id,
                    message: error.to_string(),
                }),
                Err(_) => report.failures.push(ProviderFailure {
                    provider: id,
                    message: "provider timed out".into(),
                }),
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeProvider {
        id: ProviderId,
        succeeds: bool,
    }
    #[async_trait::async_trait]
    impl Provider for FakeProvider {
        fn id(&self) -> ProviderId {
            self.id
        }
        fn capabilities(&self) -> crate::ProviderCapabilities {
            crate::ProviderCapabilities {
                search: false,
                streaming: true,
                requires_authentication: false,
                requires_subscription: false,
                experimental: true,
            }
        }
        async fn search(&self, _: &SearchQuery) -> Result<SearchResults> {
            Ok(SearchResults::default())
        }
        async fn resolve(
            &self,
            _: &crate::Track,
            _: crate::AudioQuality,
        ) -> Result<crate::StreamDescriptor> {
            if !self.succeeds {
                return Err(crate::BackendError::Unavailable("offline".into()));
            }
            Ok(crate::StreamDescriptor {
                url: "https://example.org/audio".into(),
                headers: vec![],
                format: None,
                advertised_quality: None,
                content_length_bytes: None,
            })
        }
    }
    #[tokio::test]
    async fn fallback_only_accepts_matching_recordings() {
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(FakeProvider {
            id: ProviderId::Deezer,
            succeeds: false,
        }));
        registry.register(Arc::new(FakeProvider {
            id: ProviderId::Tidal,
            succeeds: true,
        }));
        let original = crate::Track {
            provider: ProviderId::Deezer,
            id: "1".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_secs(200)),
            format: None,
            license_url: None,
        };
        let mut candidate = original.clone();
        candidate.provider = ProviderId::Tidal;
        candidate.title = "Song (Live)".into();
        assert!(
            registry
                .resolve_with_fallback(
                    &original,
                    &[candidate.clone()],
                    crate::AudioQuality::Original
                )
                .await
                .is_err()
        );
        candidate.title = "Song".into();
        assert!(
            registry
                .resolve_with_fallback(&original, &[candidate], crate::AudioQuality::Original)
                .await
                .is_ok()
        );
    }

    #[test]
    fn catalog_marks_unimplemented_providers_disabled() {
        let registry = ProviderRegistry::with_internet_archive().unwrap();
        let providers = registry.providers();

        assert_eq!(providers.len(), ProviderId::ALL.len());
        assert!(providers.iter().any(|provider| {
            provider.id == ProviderId::InternetArchive
                && provider.status == ProviderStatus::Ready
                && provider.capabilities.is_some()
        }));
        assert!(providers.iter().any(|provider| {
            provider.id == ProviderId::Tidal
                && provider.status == ProviderStatus::Disabled
                && provider.capabilities.is_none()
        }));
    }
}
