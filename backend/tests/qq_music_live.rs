use kazzu_backend::{Provider, ProviderId, QqMusicProvider, SearchQuery};

#[tokio::test]
#[ignore = "requires the live QQ Music catalogue"]
async fn searches_live_qq_music_catalogue() {
    let provider = QqMusicProvider::new().unwrap();
    let results = provider
        .search(&SearchQuery::new("独立音乐"))
        .await
        .unwrap();
    assert!(!results.tracks.is_empty());
    assert!(
        results
            .tracks
            .iter()
            .all(|track| track.provider == ProviderId::QqMusic)
    );
}
