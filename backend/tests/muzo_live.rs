//! Live check is opt-in. Both key and exact authorized IDs must come from the integrator.
use kazzu_backend::{AudioQuality, MuzoDataProvider, Provider, SearchQuery, decode_stream};

/// Set `MUZO_DATA_API_KEY`, `MUZO_DATA_AUTHORIZED_IDS` (comma-separated exact IDs),
/// and `MUZO_DATA_QUERY`; then run `cargo test --test muzo_live -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "requires a Muzo Data key and integrator-authorized IDs; run explicitly with --ignored"]
async fn live_muzo_search_resolve_decode_to_eof() {
    let key = std::env::var("MUZO_DATA_API_KEY").expect("set MUZO_DATA_API_KEY");
    let ids = std::env::var("MUZO_DATA_AUTHORIZED_IDS").expect("set exact authorized IDs");
    let ids: Vec<String> = ids
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    assert!(!ids.is_empty(), "set at least one exact authorized ID");
    let query = std::env::var("MUZO_DATA_QUERY").expect("set MUZO_DATA_QUERY");
    let provider = MuzoDataProvider::new(key, ids.clone()).expect("valid API key");
    let result = provider
        .search(&SearchQuery::new(query))
        .await
        .expect("textual search");
    let track = result
        .tracks
        .iter()
        .find(|track| ids.contains(&track.id))
        .expect("search returned an explicitly authorized ID");
    let title = track.title.clone();
    let descriptor = provider
        .resolve(track, AudioQuality::Lossless)
        .await
        .expect("resolve authorized FLAC");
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
