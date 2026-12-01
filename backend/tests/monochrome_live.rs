use std::{sync::Arc, time::Duration};

use kazzu_backend::{
    AudioQuality, MonochromeProvider, ProviderRegistry, SearchQuery, YouTubeMusicProvider,
    decode_stream,
};
use rodio::Source;

#[tokio::test]
#[ignore = "requires live YouTube Music and Monochrome search/Range streaming"]
async fn finds_and_decodes_a_matching_youtube_music_track_from_monochrome() {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(YouTubeMusicProvider::new().await.unwrap()));
    registry.register(Arc::new(MonochromeProvider::new().unwrap()));

    let search = registry
        .search(&SearchQuery::new("Daft Punk Get Lucky"))
        .await;
    assert!(search.failures.is_empty(), "{:?}", search.failures);
    let selected = search
        .results
        .tracks
        .into_iter()
        .find(|track| track.title.to_lowercase().contains("get lucky"))
        .expect("YouTube Music should return Get Lucky by Daft Punk");

    let lookup = registry.sources_for(&selected).await;
    assert!(lookup.failures.is_empty(), "{:?}", lookup.failures);
    let sources = lookup
        .sources
        .into_iter()
        .filter(|track| track.provider == kazzu_backend::ProviderId::Monochrome)
        .collect::<Vec<_>>();
    assert!(!sources.is_empty(), "Monochrome did not match {selected:?}");

    let stream = registry
        .resolve_with_fallback(&selected, &sources, AudioQuality::Lossless)
        .await
        .unwrap();
    assert_eq!(
        stream.format.as_ref().map(|format| format.codec.as_str()),
        Some("flac")
    );
    assert!(
        stream
            .format
            .as_ref()
            .and_then(|format| format.sample_rate_hz)
            .is_some()
    );
    assert!(
        stream
            .format
            .as_ref()
            .and_then(|format| format.bit_depth)
            .is_some()
    );

    let expected = selected.duration;
    let (duration, non_silent) = tokio::task::spawn_blocking(move || {
        let decoder = decode_stream(&stream).unwrap();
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
    if let Some(expected) = expected {
        assert!(
            duration.abs_diff(expected) <= Duration::from_secs(2),
            "decoded {duration:?}, YTM catalogue reports {expected:?}"
        );
    }
}
