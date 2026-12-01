//! Live check is opt-in and uses YouTube Music plus the configured Muzo API key.
use kazzu_backend::{
    AudioQuality, MuzoDataProvider, Provider, SearchQuery, YouTubeMusicProvider, decode_stream,
};

/// Set `MUZO_DATA_API_KEY` and `MUZO_DATA_QUERY`; then run
/// `cargo test --test muzo_live -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "requires live YouTube Music and Muzo Data access; run explicitly with --ignored"]
async fn live_youtube_catalog_to_muzo_resolve_and_decode_to_eof() {
    let key = std::env::var("MUZO_DATA_API_KEY").expect("set MUZO_DATA_API_KEY");
    let query = std::env::var("MUZO_DATA_QUERY").expect("set MUZO_DATA_QUERY");
    let muzo = MuzoDataProvider::new(key).expect("valid API key");
    let youtube = YouTubeMusicProvider::new()
        .await
        .expect("YouTube Music catalogue client");
    let results = youtube
        .search(&SearchQuery::new(query))
        .await
        .expect("YouTube Music text search");
    let track = results
        .tracks
        .first()
        .expect("text search returned at least one YouTube Music track");
    let source = muzo
        .source_for_catalog_track(track)
        .expect("YouTube Music video ID maps to a Muzo source");
    let title = track.title.clone();
    let descriptor = muzo
        .resolve(&source, AudioQuality::Lossless)
        .await
        .expect("resolve FLAC");
    let source_format = descriptor.format.clone();
    let samples = tokio::task::spawn_blocking(move || {
        decode_stream(&descriptor).map(|source| source.count())
    })
    .await
    .expect("decode worker")
    .expect("decode FLAC to EOF");
    assert!(samples > 0, "decoded stream must contain samples");
    eprintln!("decoded {samples} samples for {title}; resolved source format {source_format:?}");
}
