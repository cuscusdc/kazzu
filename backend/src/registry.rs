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
    RequiresLocalProcess,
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

/// Streaming candidates for a selected YouTube Music catalogue track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceLookupReport {
    pub sources: Vec<crate::Track>,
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

    /// Internet Archive and experimental public source adapters for publicly
    /// playable recordings. NetEase availability varies by track and region.
    pub fn with_public_streams() -> Result<Self> {
        let mut registry = Self::with_internet_archive()?;
        registry.register(Arc::new(NetEaseProvider::new()?));
        registry.register(Arc::new(crate::MonochromeProvider::new()?));
        Ok(registry)
    }

    /// Register a caller-selected `binimum/hifi-api` compatible TIDAL gateway.
    /// The endpoint is never guessed or selected from an unverified public list.
    pub fn register_tidal_hifi_gateway(&mut self, base_url: &str) -> Result<()> {
        self.register(Arc::new(crate::TidalHifiProvider::new(base_url)?));
        Ok(())
    }

    /// Ready-to-use text search in YouTube Music with public stream-capable
    /// providers registered for matching. Sources remain opt-in per match.
    pub async fn with_youtube_music_and_public_streams() -> Result<Self> {
        Self::with_youtube_music_and_sources(std::iter::empty()).await
    }

    /// Configure the TIDAL HTTP gateway without exposing its catalogue in the
    /// app search results. The gateway is queried only for source matching.
    pub async fn with_youtube_music_and_tidal_gateway(tidal_base_url: &str) -> Result<Self> {
        let tidal: Arc<dyn Provider> = Arc::new(crate::TidalHifiProvider::new(tidal_base_url)?);
        Self::with_youtube_music_and_sources([tidal]).await
    }

    /// Build the app registry with YouTube Music as its only visible catalogue
    /// and explicitly supplied adapters for internal source matching.
    pub async fn with_youtube_music_and_sources(
        source_providers: impl IntoIterator<Item = Arc<dyn Provider>>,
    ) -> Result<Self> {
        let mut registry = Self::with_public_streams()?;
        for provider in source_providers {
            if provider.id() != ProviderId::YouTubeMusic {
                registry.register(provider);
            }
        }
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
                    status: if *id == ProviderId::Spotify {
                        ProviderStatus::RequiresLocalProcess
                    } else {
                        ProviderStatus::Disabled
                    },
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
                let provider = self.providers.get(&track.provider)?;
                if track != original {
                    let directly_mapped = provider
                        .source_for_catalog_track(original)
                        .as_ref()
                        .is_some_and(|mapped| {
                            mapped == track
                                && crate::matching::direct_mapping_matches(original, mapped)
                        });
                    if !directly_mapped && !crate::same_recording(original, track) {
                        return None;
                    }
                }
                (provider.capabilities().streaming
                    && seen.insert((track.provider, track.id.as_str())))
                .then_some((track, provider))
            })
    }

    /// Search with an explicitly supplied bounded cache. Failed or partial searches are not cached.
    pub async fn search_cached(
        &self,
        query: &SearchQuery,
        cache: &crate::MetadataCache,
    ) -> SearchReport {
        if let Some(result) = cache.get(self.cache_scope, query) {
            return result;
        }
        let result = self.search(query).await;
        if result.failures.is_empty() {
            cache.insert(self.cache_scope, query.clone(), result.clone());
        }
        result
    }

    /// Search the app's visible catalogue. This deliberately queries only
    /// YouTube Music; other providers are queried internally by
    /// `search_youtube_music_with_sources` and never mixed into these results.
    pub async fn search(&self, query: &SearchQuery) -> SearchReport {
        let mut report = SearchReport::default();
        let Some(provider) = self.providers.get(&ProviderId::YouTubeMusic) else {
            report.failures.push(ProviderFailure {
                provider: ProviderId::YouTubeMusic,
                message: "YouTube Music catalogue is not registered".into(),
            });
            return report;
        };
        match timeout(self.provider_timeout, provider.search_with_failures(query)).await {
            Ok(Ok((results, failures))) => {
                report.results = results;
                report
                    .failures
                    .extend(failures.into_iter().map(|message| ProviderFailure {
                        provider: ProviderId::YouTubeMusic,
                        message,
                    }));
            }
            Ok(Err(error)) => report.failures.push(ProviderFailure {
                provider: ProviderId::YouTubeMusic,
                message: error.to_string(),
            }),
            Err(_) => report.failures.push(ProviderFailure {
                provider: ProviderId::YouTubeMusic,
                message: "provider timed out".into(),
            }),
        }
        report
    }

    /// Look up equivalent playback sources after the user selects a YouTube
    /// Music catalogue track. Provider search text is built from the selected
    /// track's metadata; provider IDs are kept internal to playback.
    pub async fn sources_for(&self, catalog_track: &crate::Track) -> SourceLookupReport {
        let mut report = SourceLookupReport::default();
        if catalog_track.provider != ProviderId::YouTubeMusic {
            report.failures.push(ProviderFailure {
                provider: catalog_track.provider,
                message: "source lookup requires a YouTube Music catalogue track".into(),
            });
            return report;
        }

        let mut direct = Vec::new();
        let mut searchable = Vec::new();
        let source_query = source_query(catalog_track);
        for provider in self.providers.values() {
            if provider.id() == ProviderId::YouTubeMusic || !provider.capabilities().streaming {
                continue;
            }
            if let Some(track) = provider.source_for_catalog_track(catalog_track)
                && track.provider == provider.id()
                && !track.id.trim().is_empty()
                && crate::matching::direct_mapping_matches(catalog_track, &track)
            {
                direct.push(track);
            }
            if provider.capabilities().search && !source_query.text.is_empty() {
                searchable.push(Arc::clone(provider));
            }
        }

        let mut outcomes = stream::iter(searchable)
            .map(|provider| {
                let query = source_query.clone();
                async move {
                    let id = provider.id();
                    (
                        id,
                        timeout(
                            self.provider_timeout,
                            provider.search_for_recording(catalog_track, &query),
                        )
                        .await,
                    )
                }
            })
            .buffer_unordered(self.concurrency)
            .collect::<Vec<_>>()
            .await;
        outcomes.sort_by_key(|(id, _)| *id);

        let mut seen = std::collections::BTreeSet::new();
        for track in direct {
            if seen.insert((track.provider, track.id.clone())) {
                report.sources.push(track);
            }
        }
        for (id, outcome) in outcomes {
            match outcome {
                Ok(Ok(results)) => {
                    report
                        .sources
                        .extend(results.tracks.into_iter().filter(|candidate| {
                            candidate.provider == id
                                && crate::same_recording(catalog_track, candidate)
                                && seen.insert((candidate.provider, candidate.id.clone()))
                        }));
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
            .sources
            .sort_by_key(|track| source_priority(track.provider));
        report
    }

    /// Convenience operation for preloading matches for every visible result.
    /// The app's search screen should normally call `search()` first and invoke
    /// `sources_for()` only after a track is selected.
    pub async fn search_youtube_music_with_sources(
        &self,
        query: &SearchQuery,
    ) -> YouTubeMusicSearchReport {
        let mut report = YouTubeMusicSearchReport::default();
        let catalog_report = self.search(query).await;
        if !catalog_report.failures.is_empty() {
            report.failures = catalog_report.failures;
            return report;
        }
        report.catalog = catalog_report.results;

        let catalog_tracks = report.catalog.tracks.clone();
        let mut lookups = stream::iter(catalog_tracks.into_iter().enumerate())
            .map(|(index, catalog_track)| async move {
                let lookup = self.sources_for(&catalog_track).await;
                (index, catalog_track, lookup)
            })
            .buffer_unordered(2)
            .collect::<Vec<_>>()
            .await;
        lookups.sort_by_key(|(index, _, _)| *index);
        for (_, catalog_track, lookup) in lookups {
            report.failures.extend(lookup.failures);
            report.tracks.push(TrackSources {
                catalog_track,
                sources: lookup.sources,
            });
        }
        report
    }
}

fn source_query(track: &crate::Track) -> SearchQuery {
    let mut parts = track.artists.clone();
    parts.push(track.title.clone());
    SearchQuery {
        text: parts
            .into_iter()
            .map(|part| part.trim().to_owned())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        limit: 10,
    }
}

fn source_priority(provider: ProviderId) -> u8 {
    match provider {
        ProviderId::Tidal | ProviderId::Monochrome => 0,
        ProviderId::Qobuz => 1,
        ProviderId::AmazonMusic => 2,
        ProviderId::AppleMusic => 3,
        ProviderId::Deezer => 4,
        ProviderId::NetEase => 5,
        ProviderId::QqMusic => 6,
        ProviderId::KuGou => 7,
        ProviderId::Kuwo => 8,
        ProviderId::Migu => 9,
        ProviderId::Joox => 10,
        ProviderId::Bilibili => 11,
        ProviderId::InternetArchive => 12,
        ProviderId::MuzoData => 99,
        ProviderId::Spotify => 100,
        ProviderId::YouTubeMusic => 101,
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

    struct DirectSourceProvider {
        id: ProviderId,
    }

    #[async_trait::async_trait]
    impl Provider for DirectSourceProvider {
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

        fn source_for_catalog_track(&self, catalog_track: &crate::Track) -> Option<crate::Track> {
            let mut source = catalog_track.clone();
            source.provider = self.id;
            Some(source)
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
    async fn visible_search_queries_only_youtube_music() {
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::YouTubeMusic,
            results: SearchResults {
                tracks: vec![catalog_track(
                    ProviderId::YouTubeMusic,
                    "visible-id",
                    "Song",
                )],
                ..Default::default()
            },
            streaming: false,
        }));
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::NetEase,
            results: SearchResults {
                tracks: vec![catalog_track(ProviderId::NetEase, "internal-id", "Song")],
                ..Default::default()
            },
            streaming: true,
        }));

        let report = registry.search(&SearchQuery::new("Artist Song")).await;
        assert!(report.failures.is_empty());
        assert_eq!(report.results.tracks.len(), 1);
        assert_eq!(report.results.tracks[0].provider, ProviderId::YouTubeMusic);
        assert_eq!(report.results.tracks[0].id, "visible-id");
    }

    #[tokio::test]
    async fn qobuz_mirror_is_an_internal_strictly_matched_playback_source() {
        use axum::{
            Json, Router,
            extract::Query,
            http::{HeaderMap, HeaderValue, StatusCode},
            routing::get,
        };
        use std::collections::HashMap;

        const API_KEY: &str = "test-only-secret";
        let flac = include_bytes!("../tests/fixtures/muzo-synthetic.flac");
        let app = Router::new()
            .route(
                "/api/search",
                get(|headers: HeaderMap, Query(query): Query<HashMap<String, String>>| async move {
                    assert_eq!(headers.get("x-api-key").unwrap(), API_KEY);
                    assert_eq!(query.get("title").map(String::as_str), Some("Song"));
                    assert_eq!(query.get("artist").map(String::as_str), Some("Artist"));
                    assert_eq!(query.get("limit").map(String::as_str), Some("10"));
                    Json(serde_json::json!({"results":[
                        {"track_id":"456","title":"Song","artist":"Artist","album":"Album","duration_ms":100},
                        {"track_id":"457","title":"Song (Live)","artist":"Artist","album":"Album","duration_ms":100}
                    ]}))
                }),
            )
            .route(
                "/api/stream/456",
                get(move |headers: HeaderMap| async move {
                    assert_eq!(headers.get("x-api-key").unwrap(), API_KEY);
                    let range = headers.get("range").and_then(|value| value.to_str().ok());
                    assert!(range.is_none() || range == Some("bytes=0-41"));
                    let mut response = axum::response::Response::new(axum::body::Body::from(
                        flac.to_vec(),
                    ));
                    *response.status_mut() = StatusCode::OK;
                    response.headers_mut().insert(
                        "content-type",
                        HeaderValue::from_static("audio/flac"),
                    );
                    response.headers_mut().insert(
                        "content-length",
                        HeaderValue::from_str(&flac.len().to_string()).unwrap(),
                    );
                    response
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut catalog = catalog_track(ProviderId::YouTubeMusic, "yt-video", "Song");
        catalog.duration = Some(Duration::from_millis(100));
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::YouTubeMusic,
            results: SearchResults {
                tracks: vec![catalog.clone()],
                ..Default::default()
            },
            streaming: false,
        }));
        registry.register(Arc::new(
            crate::QobuzMirrorProvider::new(format!("http://{address}"), API_KEY).unwrap(),
        ));

        let visible = registry.search(&SearchQuery::new("Artist Song")).await;
        assert!(visible.failures.is_empty(), "{:?}", visible.failures);
        assert_eq!(visible.results.tracks, [catalog.clone()]);

        let lookup = registry.sources_for(&catalog).await;
        assert!(lookup.failures.is_empty(), "{:?}", lookup.failures);
        assert_eq!(lookup.sources.len(), 1);
        assert_eq!(lookup.sources[0].provider, ProviderId::Qobuz);
        assert_eq!(lookup.sources[0].id, "456");

        let descriptor = registry
            .resolve_with_fallback(&catalog, &lookup.sources, crate::AudioQuality::Lossless)
            .await
            .unwrap();
        assert_eq!(descriptor.content_length_bytes, Some(flac.len() as u64));
        let (samples, non_silent) = tokio::task::spawn_blocking(move || {
            let decoder = crate::decode_stream(&descriptor).unwrap();
            decoder.fold((0_u64, false), |(count, non_silent), sample| {
                (count + 1, non_silent || sample.abs() > 0.001)
            })
        })
        .await
        .unwrap();
        assert_eq!(samples, 8_820);
        assert!(non_silent);
        server.abort();
    }

    #[tokio::test]
    async fn selected_track_lookup_searches_by_metadata_and_orders_rippers_last() {
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::NetEase,
            results: SearchResults {
                tracks: vec![catalog_track(ProviderId::NetEase, "netease-id", "Song")],
                ..Default::default()
            },
            streaming: true,
        }));
        registry.register(Arc::new(DirectSourceProvider {
            id: ProviderId::MuzoData,
        }));
        registry.register(Arc::new(DirectSourceProvider {
            id: ProviderId::Tidal,
        }));

        let report = registry
            .sources_for(&catalog_track(
                ProviderId::YouTubeMusic,
                "youtube-id",
                "Song",
            ))
            .await;
        assert!(report.failures.is_empty());
        assert_eq!(
            report
                .sources
                .iter()
                .map(|source| source.provider)
                .collect::<Vec<_>>(),
            [ProviderId::Tidal, ProviderId::NetEase, ProviderId::MuzoData]
        );
        assert_eq!(report.sources[1].id, "netease-id");
    }

    #[tokio::test]
    async fn source_lookup_rejects_non_youtube_catalog_tracks() {
        let registry = ProviderRegistry::new();
        let report = registry
            .sources_for(&catalog_track(ProviderId::NetEase, "id", "Song"))
            .await;
        assert!(report.sources.is_empty());
        assert_eq!(report.failures.len(), 1);
    }

    #[test]
    fn direct_catalog_mapping_is_accepted_for_playback_without_full_metadata() {
        let mut registry = ProviderRegistry::new();
        let provider = Arc::new(DirectSourceProvider {
            id: ProviderId::MuzoData,
        });
        let catalog = crate::Track {
            provider: ProviderId::YouTubeMusic,
            id: "youtube-id".into(),
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: None,
        };
        let source = provider.source_for_catalog_track(&catalog).unwrap();
        registry.register(provider);
        let playable = registry
            .playable_sources(&catalog, std::slice::from_ref(&source))
            .map(|(track, _)| track.provider)
            .collect::<Vec<_>>();
        assert_eq!(playable, [ProviderId::MuzoData]);

        let mut unrelated = source;
        unrelated.title = "A different recording".into();
        assert!(
            registry
                .playable_sources(&catalog, &[unrelated])
                .next()
                .is_none()
        );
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
        assert!(providers.iter().any(|provider| {
            provider.id == ProviderId::Spotify
                && provider.status == ProviderStatus::RequiresLocalProcess
                && provider.capabilities.is_none()
        }));
    }

    #[test]
    fn public_source_builder_registers_monochrome_as_experimental() {
        let registry = ProviderRegistry::with_public_streams().unwrap();
        let info = registry
            .providers()
            .into_iter()
            .find(|provider| provider.id == ProviderId::Monochrome)
            .unwrap();
        assert_eq!(info.status, ProviderStatus::Experimental);
        assert!(info.capabilities.unwrap().streaming);
    }

    #[tokio::test]
    async fn tidal_gateway_is_an_internal_strictly_matched_playback_source_with_seek() {
        use axum::{
            Json, Router,
            extract::Query,
            http::{HeaderMap, HeaderValue, StatusCode},
            routing::get,
        };
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use rodio::Source;
        use std::collections::HashMap;
        use std::sync::atomic::AtomicUsize;

        let flac =
            bytes::Bytes::from_static(include_bytes!("../tests/fixtures/muzo-synthetic.flac"));
        let range_requests = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let flac_url = format!("http://{address}/cdn/track.flac");
        let manifest = serde_json::json!({
            "mimeType": "audio/flac",
            "codecs": "flac",
            "encryptionType": "NONE",
            "urls": [flac_url],
            "fileSize": flac.len()
        });
        let track_data = serde_json::json!({
            "trackId": 901,
            "assetPresentation": "FULL",
            "audioQuality": "LOSSLESS",
            "manifestMimeType": "application/vnd.tidal.bts",
            "manifest": STANDARD.encode(serde_json::to_vec(&manifest).unwrap()),
            "bitDepth": 16,
            "sampleRate": 44100
        });
        let info_data = serde_json::json!({
            "id": "901",
            "title": "Song",
            "duration": 1,
            "allowStreaming": true,
            "streamReady": true,
            "payToStream": false,
            "premiumStreamingOnly": false,
            "artists": [{"name": "Artist"}],
            "album": {"title": "Album"}
        });
        let live_mismatch = serde_json::json!({
            "id": "902",
            "title": "Song (Live)",
            "duration": 1,
            "allowStreaming": true,
            "streamReady": true,
            "payToStream": false,
            "premiumStreamingOnly": false,
            "artists": [{"name": "Artist"}],
            "album": {"title": "Album"}
        });

        let app = Router::new()
            .route(
                "/search/",
                get({
                    let info_data = info_data.clone();
                    let live_mismatch = live_mismatch.clone();
                    move |Query(params): Query<HashMap<String, String>>| {
                        let info_data = info_data.clone();
                        let live_mismatch = live_mismatch.clone();
                        async move {
                            assert_eq!(params.get("s").map(String::as_str), Some("Artist Song"));
                            Json(serde_json::json!({
                                "version": "test",
                                "data": { "items": [live_mismatch, info_data] }
                            }))
                        }
                    }
                }),
            )
            .route(
                "/info/",
                get(move || {
                    let info_data = info_data.clone();
                    async move { Json(serde_json::json!({"version": "test", "data": info_data})) }
                }),
            )
            .route(
                "/track/",
                get(|| async move {
                    let mut response = axum::response::Response::new(axum::body::Body::empty());
                    *response.status_mut() = StatusCode::ACCEPTED;
                    response.headers_mut().insert(
                        axum::http::header::LOCATION,
                        HeaderValue::from_static("/playback/requests/req-42"),
                    );
                    response.headers_mut().insert(
                        axum::http::header::RETRY_AFTER,
                        HeaderValue::from_static("0"),
                    );
                    response
                }),
            )
            .route(
                "/playback/requests/req-42",
                get(move || {
                    let track_data = track_data.clone();
                    async move { Json(serde_json::json!({"version": "test", "data": track_data})) }
                }),
            )
            .route(
                "/cdn/track.flac",
                get({
                    let flac = flac.clone();
                    let range_requests = Arc::clone(&range_requests);
                    move |headers: HeaderMap| {
                        let flac = flac.clone();
                        let range_requests = Arc::clone(&range_requests);
                        async move {
                            let start = headers
                                .get("range")
                                .and_then(|v| v.to_str().ok())
                                .and_then(|v| v.strip_prefix("bytes="))
                                .and_then(|v| v.strip_suffix('-'))
                                .and_then(|v| v.parse::<usize>().ok())
                                .map(|offset| {
                                    range_requests.fetch_add(1, Ordering::SeqCst);
                                    offset.min(flac.len())
                                })
                                .unwrap_or(0);
                            let status = if headers.contains_key("range") {
                                StatusCode::PARTIAL_CONTENT
                            } else {
                                StatusCode::OK
                            };
                            let slice = flac.slice(start..);
                            let mut response = axum::response::Response::new(
                                axum::body::Body::from(slice.clone()),
                            );
                            *response.status_mut() = status;
                            response.headers_mut().insert(
                                axum::http::header::CONTENT_TYPE,
                                HeaderValue::from_static("audio/flac"),
                            );
                            response.headers_mut().insert(
                                axum::http::header::ACCEPT_RANGES,
                                HeaderValue::from_static("bytes"),
                            );
                            if headers.contains_key("range") && !slice.is_empty() {
                                let end = flac.len() - 1;
                                let content_range = format!("bytes {start}-{end}/{}", flac.len());
                                response.headers_mut().insert(
                                    axum::http::header::CONTENT_RANGE,
                                    HeaderValue::from_str(&content_range).unwrap(),
                                );
                            }
                            response.headers_mut().insert(
                                axum::http::header::CONTENT_LENGTH,
                                HeaderValue::from_str(&slice.len().to_string()).unwrap(),
                            );
                            response
                        }
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut catalog = catalog_track(ProviderId::YouTubeMusic, "yt-video", "Song");
        catalog.duration = Some(Duration::from_secs(1));
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::YouTubeMusic,
            results: SearchResults {
                tracks: vec![catalog.clone()],
                ..Default::default()
            },
            streaming: false,
        }));
        registry
            .register_tidal_hifi_gateway(&format!("http://{address}"))
            .unwrap();

        let visible = registry.search(&SearchQuery::new("Artist Song")).await;
        assert_eq!(visible.results.tracks, [catalog.clone()]);

        let lookup = registry.sources_for(&catalog).await;
        assert!(lookup.failures.is_empty(), "{:?}", lookup.failures);
        assert_eq!(lookup.sources.len(), 1);
        assert_eq!(lookup.sources[0].provider, ProviderId::Tidal);
        assert_eq!(lookup.sources[0].id, "901");

        let descriptor = registry
            .resolve_with_fallback(&catalog, &lookup.sources, crate::AudioQuality::Lossless)
            .await
            .unwrap();
        let (samples, non_silent, seek_ok) = tokio::task::spawn_blocking(move || {
            let mut decoder = crate::decode_stream(&descriptor).unwrap();
            let seek_ok = decoder.try_seek(Duration::from_millis(20)).is_ok();
            let _ = decoder.try_seek(Duration::ZERO);
            let (samples, non_silent) = decoder
                .fold((0_u64, false), |(count, non_silent), sample| {
                    (count + 1, non_silent || sample.abs() > 0.001)
                });
            (samples, non_silent, seek_ok)
        })
        .await
        .unwrap();
        assert!(seek_ok);
        assert!(range_requests.load(Ordering::SeqCst) >= 1);
        assert_eq!(samples, 8_820);
        assert!(non_silent);
        server.abort();
    }

    #[tokio::test]
    async fn falls_back_from_failing_tidal_gateway_to_qobuz_mirror_end_to_end() {
        use axum::{
            Json, Router,
            http::{HeaderValue, StatusCode},
            routing::get,
        };

        const API_KEY: &str = "test-only-secret";
        let flac = include_bytes!("../tests/fixtures/muzo-synthetic.flac");
        let app = Router::new()
            .route(
                "/search/",
                get(|| async move {
                    Json(serde_json::json!({
                        "version": "test",
                        "data": {
                            "items": [{
                                "id": "901",
                                "title": "Song",
                                "duration": 1,
                                "artists": [{"name": "Artist"}],
                                "album": {"title": "Album"}
                            }]
                        }
                    }))
                }),
            )
            .route("/info/", get(|| async move { StatusCode::UNAUTHORIZED }))
            .route(
                "/api/search",
                get(|| async move {
                    Json(serde_json::json!({"results": [{
                        "track_id": "456",
                        "title": "Song",
                        "artist": "Artist",
                        "album": "Album",
                        "duration_ms": 100
                    }]}))
                }),
            )
            .route(
                "/api/stream/456",
                get(move || async move {
                    let mut response =
                        axum::response::Response::new(axum::body::Body::from(flac.to_vec()));
                    *response.status_mut() = StatusCode::OK;
                    response.headers_mut().insert(
                        axum::http::header::CONTENT_TYPE,
                        HeaderValue::from_static("audio/flac"),
                    );
                    response.headers_mut().insert(
                        axum::http::header::CONTENT_LENGTH,
                        HeaderValue::from_str(&flac.len().to_string()).unwrap(),
                    );
                    response
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut catalog = catalog_track(ProviderId::YouTubeMusic, "yt-video", "Song");
        catalog.duration = Some(Duration::from_millis(100));
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(SearchProvider {
            id: ProviderId::YouTubeMusic,
            results: SearchResults {
                tracks: vec![catalog.clone()],
                ..Default::default()
            },
            streaming: false,
        }));
        registry
            .register_tidal_hifi_gateway(&format!("http://{address}"))
            .unwrap();
        registry.register(Arc::new(
            crate::QobuzMirrorProvider::new(format!("http://{address}"), API_KEY).unwrap(),
        ));

        let lookup = registry.sources_for(&catalog).await;
        assert!(lookup.failures.is_empty(), "{:?}", lookup.failures);
        assert_eq!(lookup.sources.len(), 2);
        assert_eq!(lookup.sources[0].provider, ProviderId::Tidal);
        assert_eq!(lookup.sources[1].provider, ProviderId::Qobuz);

        let client = crate::StreamingClient::new().unwrap();
        let opened = registry
            .open_with_fallback(
                &client,
                &catalog,
                &lookup.sources,
                crate::AudioQuality::Lossless,
            )
            .await
            .unwrap();
        assert_eq!(opened.track.provider, ProviderId::Qobuz);

        let descriptor = opened.descriptor;
        let samples =
            tokio::task::spawn_blocking(move || crate::decode_stream(&descriptor).unwrap().count())
                .await
                .unwrap();
        assert_eq!(samples, 8_820);
        server.abort();
    }
}
