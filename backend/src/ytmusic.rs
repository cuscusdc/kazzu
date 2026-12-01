//! YouTube Music catalog search. This adapter deliberately does not resolve or
//! stream media; its IDs are metadata used by the matching layer internally.
use async_trait::async_trait;
use std::time::Duration;
use ytmapi_rs::{
    YtMusic,
    auth::noauth::NoAuthToken,
    common::YoutubeID,
    parse::{SearchResultAlbum, SearchResultArtist, SearchResultSong},
};

use crate::{
    Album, Artist, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};

#[derive(Clone)]
pub struct YouTubeMusicProvider {
    client: std::sync::Arc<YtMusic<NoAuthToken>>,
}

impl YouTubeMusicProvider {
    pub async fn new() -> Result<Self> {
        let client = tokio::time::timeout(Duration::from_secs(15), YtMusic::new_unauthenticated())
            .await
            .map_err(|_| {
                BackendError::Unavailable("YouTube Music client initialization timed out".into())
            })?
            .map_err(|error| {
                BackendError::Unavailable(format!("YouTube Music catalog: {error}"))
            })?;
        Ok(Self {
            client: std::sync::Arc::new(client),
        })
    }
}

fn seconds(raw: &str) -> Option<Duration> {
    let mut parts = raw.split(':').map(str::parse::<u64>);
    let first = parts.next()?.ok()?;
    let second = parts.next()?.ok()?;
    let third = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let total = match third {
        Some(value) => first
            .checked_mul(3600)?
            .checked_add(second.checked_mul(60)?)?
            .checked_add(value.ok()?)?,
        None => first.checked_mul(60)?.checked_add(second)?,
    };
    Some(Duration::from_secs(total))
}

fn image_url(images: &[ytmapi_rs::common::Thumbnail]) -> Option<String> {
    images
        .iter()
        .max_by_key(|image| image.width.saturating_mul(image.height))
        .map(|image| image.url.clone())
}

fn map_results(
    songs: Vec<SearchResultSong>,
    albums: Vec<SearchResultAlbum>,
    artists: Vec<SearchResultArtist>,
    limit: usize,
) -> SearchResults {
    let tracks = songs
        .into_iter()
        .take(limit)
        .map(|song| Track {
            provider: ProviderId::YouTubeMusic,
            id: song.video_id.get_raw().to_owned(),
            title: song.title,
            artists: vec![song.artist],
            album: song.album.map(|album| album.name),
            isrc: None,
            duration: seconds(&song.duration),
            format: None,
            license_url: None,
        })
        .collect();
    let albums = albums
        .into_iter()
        .take(limit)
        .map(|album| Album {
            provider: ProviderId::YouTubeMusic,
            id: album.album_id.get_raw().to_owned(),
            title: album.title,
            artists: vec![album.artist],
            artwork_url: image_url(&album.thumbnails),
        })
        .collect();
    let artists = artists
        .into_iter()
        .take(limit)
        .map(|artist| Artist {
            provider: ProviderId::YouTubeMusic,
            id: artist.browse_id.get_raw().to_owned(),
            name: artist.artist,
            artwork_url: image_url(&artist.thumbnails),
        })
        .collect();
    SearchResults {
        tracks,
        albums,
        artists,
    }
}

#[async_trait]
impl Provider for YouTubeMusicProvider {
    fn id(&self) -> ProviderId {
        ProviderId::YouTubeMusic
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: false,
            requires_authentication: false,
            requires_subscription: false,
            experimental: true,
        }
    }
    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        self.search_with_failures(query)
            .await
            .map(|(results, _failures)| results)
    }
    async fn search_with_failures(
        &self,
        query: &SearchQuery,
    ) -> Result<(SearchResults, Vec<String>)> {
        let text = query.text.trim();
        let limit = query.limit.min(50);
        if text.is_empty() || limit == 0 {
            return Ok((SearchResults::default(), Vec::new()));
        }
        let (songs, albums, artists) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(
                self.client.search_songs(text),
                self.client.search_albums(text),
                self.client.search_artists(text),
            )
        })
        .await
        .map_err(|_| BackendError::Unavailable("YouTube Music search timed out".into()))?;

        let mut failures = Vec::new();
        let songs = match songs {
            Ok(songs) => songs,
            Err(error) => {
                failures.push(format!("songs: {error}"));
                Vec::new()
            }
        };
        let albums = match albums {
            Ok(albums) => albums,
            Err(error) => {
                failures.push(format!("albums: {error}"));
                Vec::new()
            }
        };
        let artists = match artists {
            Ok(artists) => artists,
            Err(error) => {
                failures.push(format!("artists: {error}"));
                Vec::new()
            }
        };
        if failures.len() == 3 {
            return Err(BackendError::Unavailable(format!(
                "YouTube Music catalog search failed: {}",
                failures.join("; ")
            )));
        }
        Ok((map_results(songs, albums, artists, limit), failures))
    }
    async fn resolve(&self, _track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        Err(BackendError::Unavailable(
            "YouTube Music adapter provides catalog search only".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_duration_and_rejects_invalid_values() {
        assert_eq!(seconds("3:07"), Some(Duration::from_secs(187)));
        assert_eq!(seconds("1:03:07"), Some(Duration::from_secs(3787)));
        assert_eq!(seconds("live"), None);
    }

    #[test]
    fn maps_text_search_results_and_ids_as_internal_metadata() {
        let songs = serde_json::from_value(serde_json::json!([{
            "title":"Song","artist":"Artist","album":null,"duration":"3:07","plays":"","explicit":"NotExplicit","video_id":"internal-video-id","thumbnails":[{"width":100,"height":100,"url":"https://img.test/cover"}]
        }])).unwrap();
        let albums = serde_json::from_value(serde_json::json!([{
            "title":"Album","artist":"Artist","year":"2024","explicit":"NotExplicit","album_id":"internal-album-id","album_type":"Album","thumbnails":[{"width":100,"height":100,"url":"https://img.test/cover"}]
        }])).unwrap();
        let artists = serde_json::from_value(serde_json::json!([{
            "artist":"Artist","browse_id":"internal-artist-id","thumbnails":[{"width":100,"height":100,"url":"https://img.test/cover"}]
        }])).unwrap();
        let mapped = map_results(songs, albums, artists, 1);
        assert_eq!(mapped.tracks[0].id, "internal-video-id");
        assert_eq!(mapped.tracks[0].duration, Some(Duration::from_secs(187)));
        assert_eq!(mapped.tracks[0].provider, ProviderId::YouTubeMusic);
        assert_eq!(mapped.albums[0].id, "internal-album-id");
        assert_eq!(mapped.artists[0].id, "internal-artist-id");
        assert_eq!(
            mapped.albums[0].artwork_url.as_deref(),
            Some("https://img.test/cover")
        );
    }
}
