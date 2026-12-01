use kazzu_backend::{Provider, ProviderId, SearchQuery, YouTubeMusicProvider};

#[tokio::test]
#[ignore = "calls the live YouTube Music catalogue; may fail when its internal API changes"]
async fn searches_live_youtube_music_catalogue_by_text() {
    let provider = YouTubeMusicProvider::new().await.unwrap();
    let results = provider
        .search(&SearchQuery::new("Radiohead Creep"))
        .await
        .unwrap();

    assert!(!results.tracks.is_empty());
    assert!(results.tracks.iter().all(|track| {
        track.provider == ProviderId::YouTubeMusic && !track.id.trim().is_empty()
    }));
    assert!(results.tracks.iter().any(|track| {
        track.title.to_ascii_lowercase().contains("creep")
            && track
                .artists
                .iter()
                .any(|artist| artist.to_ascii_lowercase().contains("radiohead"))
    }));
}
