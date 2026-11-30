use std::{collections::BTreeMap, sync::Arc, time::Duration};

use futures_util::stream::{self, StreamExt};
use tokio::time::timeout;

use crate::{Provider, ProviderId, SearchQuery, SearchResults};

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
            concurrency: 4,
            provider_timeout: Duration::from_secs(10),
        }
    }

    pub fn with_limits(mut self, concurrency: usize, provider_timeout: Duration) -> Self {
        self.concurrency = concurrency.max(1);
        self.provider_timeout = provider_timeout.max(Duration::from_millis(1));
        self
    }

    pub fn register(&mut self, provider: Arc<dyn Provider>) -> Option<Arc<dyn Provider>> {
        self.providers.insert(provider.id(), provider)
    }

    pub fn provider(&self, id: ProviderId) -> Option<&Arc<dyn Provider>> {
        self.providers.get(&id)
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.providers
            .iter()
            .map(|(id, provider)| ProviderInfo {
                id: *id,
                status: if provider.capabilities().experimental {
                    ProviderStatus::Experimental
                } else {
                    ProviderStatus::Ready
                },
                capabilities: Some(provider.capabilities()),
            })
            .collect()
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
