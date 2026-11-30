//! UI-independent orchestration for Kazzu's music providers.
//!
//! This crate owns provider registration and multi-provider search. It has no
//! dependency on Slint, a window system, or a particular async runtime. A
//! frontend can call it directly and drive the existing `kazzu-audio` engine
//! with a resolved [`kazzu_core::StreamSource`].

use std::collections::BTreeMap;
use std::sync::Arc;

use futures::stream::{self, StreamExt};
use kazzu_core::{
    Album, Artist, Playlist, Provider, ProviderCapabilities, ProviderKind, SearchQuery,
    SearchResults, Track,
};

/// Maximum number of providers queried at once by default.
pub const DEFAULT_SEARCH_CONCURRENCY: usize = 4;

/// A registered provider together with the capabilities it currently exposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderInfo {
    pub kind: ProviderKind,
    pub capabilities: ProviderCapabilities,
}

/// Error returned by one provider while other providers may still succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSearchError {
    pub provider: ProviderKind,
    pub message: String,
}

/// Combined results. A failed provider is reported without discarding results
/// returned by the providers that succeeded.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchReport {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub playlists: Vec<Playlist>,
    pub failures: Vec<ProviderSearchError>,
}

/// Deterministic registry of independently implemented music providers.
///
/// Registration order is normalized by provider kind so result ordering does
/// not depend on hash iteration or network response timing. Search requests are
/// bounded by `max_concurrency` and fan out only when explicitly called.
#[derive(Clone)]
pub struct ProviderRegistry {
    providers: BTreeMap<ProviderKind, Arc<dyn Provider>>,
    max_concurrency: usize,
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
            max_concurrency: DEFAULT_SEARCH_CONCURRENCY,
        }
    }

    /// Sets the maximum parallel requests. Zero is clamped to one.
    pub fn with_max_concurrency(mut self, max_concurrency: usize) -> Self {
        self.max_concurrency = max_concurrency.max(1);
        self
    }

    /// Registers or replaces the implementation for this provider kind.
    pub fn register(&mut self, provider: Arc<dyn Provider>) -> Option<Arc<dyn Provider>> {
        self.providers.insert(provider.kind(), provider)
    }

    pub fn provider(&self, kind: ProviderKind) -> Option<&Arc<dyn Provider>> {
        self.providers.get(&kind)
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.providers
            .iter()
            .map(|(&kind, provider)| ProviderInfo {
                kind,
                capabilities: provider.capabilities(),
            })
            .collect()
    }

    /// Searches providers that advertise search capability.
    ///
    /// The query limit is applied by each provider. Track deduplication is
    /// deliberately conservative: it requires identical normalized title and
    /// artist text plus durations within one second. This keeps versioned
    /// recordings distinct; ISRC-based matching can replace the heuristic once
    /// providers supply an ISRC in the shared model. Albums are not merged
    /// heuristically because identically named releases may be different editions.
    pub async fn search(&self, query: &SearchQuery) -> SearchReport {
        let providers: Vec<_> = self
            .providers
            .iter()
            .filter(|(_, provider)| provider.capabilities().search)
            .map(|(&kind, provider)| (kind, Arc::clone(provider)))
            .collect();

        let mut responses = stream::iter(providers)
            .map(|(kind, provider)| {
                let query = query.clone();
                async move { (kind, provider.search(&query).await) }
            })
            .buffer_unordered(self.max_concurrency)
            .collect::<Vec<_>>()
            .await;
        responses.sort_by_key(|(kind, _)| *kind);

        let mut report = SearchReport::default();
        for (kind, response) in responses {
            match response {
                Ok(results) => append_results(&mut report, results),
                Err(error) => report.failures.push(ProviderSearchError {
                    provider: kind,
                    message: error.to_string(),
                }),
            }
        }
        deduplicate_tracks(&mut report.tracks);
        report
    }
}

fn append_results(report: &mut SearchReport, mut results: SearchResults) {
    report.tracks.append(&mut results.tracks);
    report.albums.append(&mut results.albums);
    report.artists.append(&mut results.artists);
    report.playlists.append(&mut results.playlists);
}

fn deduplicate_tracks(tracks: &mut Vec<Track>) {
    let mut unique: Vec<Track> = Vec::with_capacity(tracks.len());
    for track in tracks.drain(..) {
        if !unique
            .iter()
            .any(|existing| same_recording(existing, &track))
        {
            unique.push(track);
        }
    }
    *tracks = unique;
}

fn same_recording(left: &Track, right: &Track) -> bool {
    if normalize(&left.title) != normalize(&right.title)
        || normalize(&left.artist_line()) != normalize(&right.artist_line())
    {
        return false;
    }
    let (Some(left_duration), Some(right_duration)) = (left.duration, right.duration) else {
        return false;
    };
    left_duration.abs_diff(right_duration).as_secs_f64() <= 1.0
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use async_trait::async_trait;
    use kazzu_core::{
        AlbumId, LibrarySnapshot, Playlist, PlaylistId, Provider, ProviderCapabilities,
        ProviderKind, SearchQuery, SearchResults, StreamQuality, StreamSource, Track, TrackId,
        TrackSource,
    };

    use super::*;

    struct FakeProvider {
        kind: ProviderKind,
        result: Result<SearchResults, String>,
    }

    #[async_trait]
    impl Provider for FakeProvider {
        fn kind(&self) -> ProviderKind {
            self.kind
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                search: true,
                ..ProviderCapabilities::default()
            }
        }

        async fn search(&self, _: &SearchQuery) -> kazzu_core::Result<SearchResults> {
            self.result.clone().map_err(kazzu_core::Error::Network)
        }

        async fn resolve_stream(
            &self,
            _: &Track,
            _: StreamQuality,
        ) -> kazzu_core::Result<StreamSource> {
            Err(kazzu_core::Error::Unsupported("test provider".into()))
        }

        async fn library(&self) -> kazzu_core::Result<LibrarySnapshot> {
            Ok(LibrarySnapshot::default())
        }

        async fn track(&self, _: &TrackId) -> kazzu_core::Result<Track> {
            Err(kazzu_core::Error::Unsupported("test provider".into()))
        }

        async fn album_tracks(&self, _: &AlbumId) -> kazzu_core::Result<Vec<Track>> {
            Ok(Vec::new())
        }

        async fn playlist_tracks(&self, _: &PlaylistId) -> kazzu_core::Result<Vec<Track>> {
            Ok(Vec::new())
        }
    }

    fn track(provider: ProviderKind, title: &str, duration: Option<u64>) -> Track {
        let mut track = Track::new(
            format!("{}:{title}", provider.display_name()),
            title,
            TrackSource::Remote {
                provider,
                id: title.to_owned(),
            },
        );
        track
            .artists
            .push(kazzu_core::ArtistRef::named("The Example"));
        track.duration = duration.map(Duration::from_secs);
        track
    }

    fn provider(
        kind: ProviderKind,
        result: kazzu_core::Result<SearchResults>,
    ) -> Arc<dyn Provider> {
        Arc::new(FakeProvider {
            kind,
            result: result.map_err(|error| error.to_string()),
        })
    }

    #[test]
    fn keeps_successful_provider_results_when_another_provider_fails() {
        let mut registry = ProviderRegistry::new();
        registry.register(provider(
            ProviderKind::YtMusic,
            Ok(SearchResults {
                tracks: vec![track(ProviderKind::YtMusic, "Song", Some(180))],
                playlists: vec![Playlist {
                    id: PlaylistId::new("playlist-1"),
                    provider: ProviderKind::YtMusic,
                    name: "Test playlist".into(),
                    description: None,
                    cover: None,
                    tracks: Vec::new(),
                    editable: false,
                }],
                ..SearchResults::default()
            }),
        ));
        registry.register(provider(
            ProviderKind::Tidal,
            Err(kazzu_core::Error::Network("offline".into())),
        ));

        let report = pollster::block_on(registry.search(&SearchQuery::new("Song")));
        assert_eq!(report.tracks.len(), 1);
        assert_eq!(report.playlists.len(), 1);
        assert_eq!(report.playlists[0].name, "Test playlist");
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].provider, ProviderKind::Tidal);
        assert!(report.failures[0].message.contains("offline"));
    }

    #[test]
    fn deduplicates_only_close_exact_recording_matches() {
        let mut registry = ProviderRegistry::new();
        registry.register(provider(
            ProviderKind::YtMusic,
            Ok(SearchResults {
                tracks: vec![
                    track(ProviderKind::YtMusic, "Song", Some(180)),
                    track(ProviderKind::YtMusic, "Song - Live", Some(180)),
                    track(ProviderKind::YtMusic, "Song", None),
                ],
                ..SearchResults::default()
            }),
        ));
        registry.register(provider(
            ProviderKind::Qobuz,
            Ok(SearchResults {
                tracks: vec![track(ProviderKind::Qobuz, " song ", Some(181))],
                ..SearchResults::default()
            }),
        ));

        let report = pollster::block_on(registry.search(&SearchQuery::new("Song")));
        assert_eq!(report.tracks.len(), 3);
        assert_eq!(report.tracks[0].provider(), ProviderKind::YtMusic);
        assert_eq!(report.tracks[0].title, "Song");
        assert_eq!(report.tracks[1].title, "Song - Live");
        assert_eq!(report.tracks[2].duration, None);
    }

    #[test]
    fn does_not_call_providers_without_search_capability() {
        struct NotSearchable(FakeProvider);
        #[async_trait]
        impl Provider for NotSearchable {
            fn kind(&self) -> ProviderKind {
                self.0.kind
            }
            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities::default()
            }
            async fn search(&self, _: &SearchQuery) -> kazzu_core::Result<SearchResults> {
                panic!("search called for provider without search capability")
            }
            async fn resolve_stream(
                &self,
                t: &Track,
                q: StreamQuality,
            ) -> kazzu_core::Result<StreamSource> {
                self.0.resolve_stream(t, q).await
            }
            async fn library(&self) -> kazzu_core::Result<LibrarySnapshot> {
                self.0.library().await
            }
            async fn track(&self, id: &TrackId) -> kazzu_core::Result<Track> {
                self.0.track(id).await
            }
            async fn album_tracks(&self, id: &AlbumId) -> kazzu_core::Result<Vec<Track>> {
                self.0.album_tracks(id).await
            }
            async fn playlist_tracks(&self, id: &PlaylistId) -> kazzu_core::Result<Vec<Track>> {
                self.0.playlist_tracks(id).await
            }
        }
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(NotSearchable(FakeProvider {
            kind: ProviderKind::Spotify,
            result: Ok(SearchResults::default()),
        })));
        let report = pollster::block_on(registry.search(&SearchQuery::new("Song")));
        assert!(report.tracks.is_empty());
        assert!(report.failures.is_empty());
        assert_eq!(registry.providers().len(), 1);
        assert!(!registry.providers()[0].capabilities.search);
    }

    #[test]
    fn provider_listing_is_stable_and_reports_capabilities() {
        let mut registry = ProviderRegistry::new();
        registry.register(provider(ProviderKind::Tidal, Ok(SearchResults::default())));
        registry.register(provider(
            ProviderKind::YtMusic,
            Ok(SearchResults::default()),
        ));
        let listed = registry.providers();
        assert_eq!(
            listed.iter().map(|p| p.kind).collect::<Vec<_>>(),
            vec![ProviderKind::YtMusic, ProviderKind::Tidal]
        );
        assert!(listed.iter().all(|p| p.capabilities.search));
    }
}
