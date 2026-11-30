use kazzu_backend::{DeezerProvider, Provider, SearchQuery};

#[tokio::test]
#[ignore = "requires live Deezer catalogue"]
async fn live_deezer_catalogue_search() {
    let result = DeezerProvider::new()
        .unwrap()
        .search(&SearchQuery::new("Daft Punk"))
        .await
        .unwrap();
    assert!(!result.tracks.is_empty());
    assert!(!result.albums.is_empty());
    assert!(!result.artists.is_empty());
}
