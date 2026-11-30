use kazzu_backend::{
    AudioQuality, NetEaseProvider, Provider, ProviderRegistry, SearchQuery, decode_stream,
};
use rodio::Source;
use std::{sync::Arc, time::Duration};

#[tokio::test]
#[ignore = "uses live NetEase catalogue and a complete publicly playable recording"]
async fn searches_and_decodes_a_complete_netease_recording() {
    let provider = Arc::new(NetEaseProvider::new().unwrap());
    let mut registry = ProviderRegistry::new();
    registry.register(provider.clone());
    let report = registry.search(&SearchQuery::new("独立音乐")).await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(!report.results.albums.is_empty());
    let track = report
        .results
        .tracks
        .iter()
        .find(|track| track.id == "1498335782")
        .expect("public recording should be returned by the catalogue");
    let metadata = provider.track_metadata(track).await.unwrap();
    assert_eq!(metadata.track.id, track.id);
    assert!(metadata.artwork_url.is_some());
    assert!(provider.synchronized_lyrics(track).await.unwrap().is_some());

    let expected = metadata.track.duration.unwrap();
    let descriptor = registry
        .resolve_with_fallback(&metadata.track, &[], AudioQuality::High)
        .await
        .unwrap();
    assert!(descriptor.url.starts_with("https://"));
    let (duration, non_silent) = tokio::task::spawn_blocking(move || {
        let decoder = decode_stream(&descriptor).unwrap();
        let samples_per_second =
            f64::from(decoder.sample_rate().get()) * f64::from(decoder.channels().get());
        let (samples, non_silent) = decoder.fold((0_u64, false), |(count, non_silent), sample| {
            (count + 1, non_silent || sample.abs() > 0.001)
        });
        (
            Duration::from_secs_f64(samples as f64 / samples_per_second),
            non_silent,
        )
    })
    .await
    .unwrap();
    assert!(non_silent);
    assert!(
        duration.abs_diff(expected) <= Duration::from_secs(2),
        "decoded {duration:?}, catalogue reports {expected:?}"
    );
    println!("decoded {duration:?} of {expected:?} through end of stream");
}
