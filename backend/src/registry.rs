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
    DeezerProvider, InternetArchiveProvider, NetEaseProvider, Provider, ProviderId,
    QqMusicProvider, Result, SearchQuery, SearchResults, YouTubeMusicProvider,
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

/// A YouTube Music catalogue result with equivalent stream-capable provider
/// tracks found by the same text query. Provider IDs remain backend metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackSources {
    pub catalog_track: crate::Track,
    pub sources: Vec<crate::Track>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct YouTubeMusicSearchReport {
    pub catalog: SearchResults,
    pub tracks: Vec<TrackSources>,
    pub failures: Vec<ProviderFailure>,
}

/// A selected recording source and its already-started HTTP body.
pub struct OpenedStream {
    pub track: crate::Track,
    pub descriptor: crate::StreamDescriptor,
    pub body: crate::AudioBody,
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

    /// Includes experimental catalogue searches for Deezer and QQ Music.
    pub fn with_public_catalogs() -> Result<Self> {
        let mut registry = Self::with_internet_archive()?;
        registry.register(Arc::new(DeezerProvider::new()?));
        registry.register(Arc::new(QqMusicProvider::new()?));
        Ok(registry)
    }

    /// Internet Archive and the experimental NetEase adapter for publicly
    /// playable recordings. NetEase availability varies by track and region.
    pub fn with_public_streams() -> Result<Self> {
        let mut registry = Self::with_internet_archive()?;
        registry.register(Arc::new(NetEaseProvider::new()?));
        Ok(registry)
    }

    /// Ready-to-use text search in YouTube Music with public stream-capable
    /// providers registered for matching. Sources remain opt-in per match.
    pub async fn with_youtube_music_and_public_streams() -> Result<Self> {
        let mut registry = Self::with_public_streams()?;
        registry.register(Arc::new(YouTubeMusicProvider::new().await?));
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
        for (track, provider) in self.playable_sources(original, candidates) {
            if let Ok(Ok(descriptor)) = timeout(
                self.provider_timeout,
                provider.resolve(track, quality.clone()),
            )
            .await
            {
                return Ok(descriptor);
            }
        }
        Err(crate::BackendError::Unavailable(
            "no equivalent playable source could be resolved".into(),
        ))
    }

    /// Open the first equivalent source that actually begins sending bytes.
    /// This covers startup failures such as an expired URL or a refused request.
    pub async fn open_with_fallback(
        &self,
        client: &crate::StreamingClient,
        original: &crate::Track,
        candidates: &[crate::Track],
        quality: crate::AudioQuality,
    ) -> Result<OpenedStream> {
        for (track, provider) in self.playable_sources(original, candidates) {
            let open = async {
                let descriptor = provider.resolve(track, quality.clone()).await?;
                let mut body = client.open(&descriptor, None).await?;
                let first = body.next().await.transpose()?.ok_or_else(|| {
                    crate::BackendError::Unavailable("the audio response is empty".into())
                })?;
                Ok::<_, crate::BackendError>((
                    descriptor,
                    stream::once(async { Ok(first) }).chain(body),
                ))
            };
            if let Ok(Ok((descriptor, body))) = timeout(self.provider_timeout, open).await {
                return Ok(OpenedStream {
                    track: track.clone(),
                    descriptor,
                    body: Box::pin(body),
                });
            }
        }
        Err(crate::BackendError::Unavailable(
            "no equivalent source started streaming".into(),
        ))
    }

    fn playable_sources<'a>(
        &'a self,
        original: &'a crate::Track,
        candidates: &'a [crate::Track],
    ) -> impl Iterator<Item = (&'a crate::Track, &'a Arc<dyn Provider>)> {
        let mut seen = std::collections::BTreeSet::new();
        std::iter::once(original)
            .chain(candidates)
            .filter_map(move |track| {
                if track != original && !crate::same_recording(original, track) {
                    return None;
                }
                let provider = self.providers.get(&track.provider)?;
                (provider.capabilities().streaming
                    && seen.insert((track.provider, track.id.as_str())))
                .then_some((track, provider))
            })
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

    /// Search the visible catalogue in YouTube Music, then search only
    /// stream-capable providers and attach exact recording matches. Users send
    /// text; provider-specific IDs are retained internally in the returned
    /// tracks for subsequent playback calls.
    pub async fn search_youtube_music_with_sources(
        &self,
        query: &SearchQuery,
    ) -> YouTubeMusicSearchReport {
        let mut report = YouTubeMusicSearchReport::default();
        let Some(catalog_provider) = self.providers.get(&ProviderId::YouTubeMusic) else {
            report.failures.push(ProviderFailure {
                provider: ProviderId::YouTubeMusic,
                message: "YouTube Music catalogue is not registered".into(),
            });
            return report;
        };
        let catalog = match timeout(self.provider_timeout, catalog_provider.search(query)).await {
            Ok(Ok(catalog)) => catalog,
            Ok(Err(error)) => {
                report.failures.push(ProviderFailure {
                    provider: ProviderId::YouTubeMusic,
                    message: error.to_string(),
                });
                return report;
            }
            Err(_) => {
                report.failures.push(ProviderFailure {
                    provider: ProviderId::YouTubeMusic,
                    message: "provider timed out".into(),
                });
                return report;
            }
        };
        report.catalog = catalog;

        let limit = self.provider_timeout;
        let mut outcomes = stream::iter(
            self.providers
                .values()
                .filter(|provider| {
                    provider.id() != ProviderId::YouTubeMusic
                        && provider.capabilities().search
                        && provider.capabilities().streaming
                })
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

        let mut candidates = Vec::new();
        for (id, outcome) in outcomes {
            match outcome {
                Ok(Ok(mut results)) => candidates.append(&mut results.tracks),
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

        report.tracks = report
            .catalog
            .tracks
            .iter()
            .cloned()
            .map(|catalog_track| {
                let mut seen = std::collections::BTreeSet::new();
                let sources = candidates
                    .iter()
                    .filter(|candidate| {
                        candidate.provider != catalog_track.provider
                            && crate::same_recording(&catalog_track, candidate)
                            && seen.insert((candidate.provider, candidate.id.as_str()))
                    })
                    .cloned()
                    .collect();
                TrackSources {
                    catalog_track,
                    sources,
                }
            })
            .collect();
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeProvider {
        id: ProviderId,
        url: Option<String>,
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
            let url = self
                .url
                .clone()
                .ok_or_else(|| crate::BackendError::Unavailable("offline".into()))?;
            Ok(crate::StreamDescriptor {
                url,
                headers: vec![],
                format: None,
                advertised_quality: None,
                content_length_bytes: None,
            })
        }
    }

    struct SearchProvider {
        id: ProviderId,
        results: SearchResults,
        streaming: bool,
    }

    #[async_trait::async_trait]
    impl Provider for SearchProvider {
        fn id(&self) -> ProviderId {
            self.id
        }

        fn capabilities(&self) -> crate::ProviderCapabilities {
            crate::ProviderCapabilities {
                search: true,
                streaming: self.streaming,
                requires_authentication: false,
                requires_subscription: false,
                experimental: true,
            }
        }

        async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
            assert_eq!(query.text, "Artist Song");
            Ok(self.results.clone())
        }

        async fn resolve(
            &self,
            _: &crate::Track,
            _: crate::AudioQuality,
        ) -> Result<crate::StreamDescriptor> {
            Err(crate::BackendError::Unavailable("test source".into()))
        }
    }

    fn catalog_track(provider: ProviderId, id: &str, title: &str) -> crate::Track {
        crate::Track {
            provider,
            id: id.into(),
            title: title.into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_secs(200)),
            format: None,
            license_url: None,
        }
    }

    #[tokio::test]
    async fn youtube_music_search_attaches_only_exact_streaming_matches() {
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::YouTubeMusic,
            results: SearchResults {
                tracks: vec![catalog_track(
                    ProviderId::YouTubeMusic,
                    "internal-video-id",
                    "Song",
                )],
                ..Default::default()
            },
            streaming: false,
        }));
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::NetEase,
            results: SearchResults {
                tracks: vec![catalog_track(
                    ProviderId::NetEase,
                    "public-track-id",
                    "Song",
                )],
                ..Default::default()
            },
            streaming: true,
        }));
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::Deezer,
            results: SearchResults {
                tracks: vec![catalog_track(ProviderId::Deezer, "catalog-only-id", "Song")],
                ..Default::default()
            },
            streaming: false,
        }));

        let query = SearchQuery::new("Artist Song");
        let report = registry.search_youtube_music_with_sources(&query).await;
        assert_eq!(report.catalog.tracks[0].id, "internal-video-id");
        assert_eq!(report.tracks.len(), 1);
        assert_eq!(report.tracks[0].sources.len(), 1);
        assert_eq!(report.tracks[0].sources[0].provider, ProviderId::NetEase);
        assert_eq!(report.tracks[0].sources[0].id, "public-track-id");
    }

    #[tokio::test]
    async fn fallback_only_accepts_matching_recordings() {
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(FakeProvider {
            id: ProviderId::Deezer,
            url: None,
        }));
        registry.register(Arc::new(FakeProvider {
            id: ProviderId::Tidal,
            url: Some("https://example.org/audio".into()),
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

    #[tokio::test]
    async fn falls_back_when_a_resolved_url_rejects_the_request() {
        use axum::{Router, http::StatusCode, routing::get};
        let app = Router::new()
            .route("/denied", get(|| async { StatusCode::FORBIDDEN }))
            .route("/audio", get(|| async { "synthetic audio bytes" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(FakeProvider {
            id: ProviderId::NetEase,
            url: Some(format!("http://{host}/denied")),
        }));
        registry.register(Arc::new(FakeProvider {
            id: ProviderId::InternetArchive,
            url: Some(format!("http://{host}/audio")),
        }));
        let original = crate::Track {
            provider: ProviderId::NetEase,
            id: "1".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_secs(20)),
            format: None,
            license_url: None,
        };
        let mut equivalent = original.clone();
        equivalent.provider = ProviderId::InternetArchive;
        let mut opened = registry
            .open_with_fallback(
                &crate::StreamingClient::new().unwrap(),
                &original,
                &[equivalent],
                crate::AudioQuality::Original,
            )
            .await
            .unwrap();
        assert_eq!(opened.track.provider, ProviderId::InternetArchive);
        assert_eq!(
            opened.body.next().await.unwrap().unwrap(),
            "synthetic audio bytes"
        );
        assert!(opened.body.next().await.is_none());
        server.abort();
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
