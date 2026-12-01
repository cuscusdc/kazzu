use kazzu_backend::{
    AudioQuality, ProviderId, ProviderRegistry, SearchQuery, TidalHifiProvider,
    YouTubeMusicProvider, decode_stream,
};
use rodio::Source;
use std::{sync::Arc, time::Duration};

/// Opt in with:
/// `KAZZU_TIDAL_GATEWAY_URL=https://gateway.example cargo test --manifest-path backend/Cargo.toml --locked --test tidal_live -- --ignored`
#[tokio::test]
#[ignore = "requires live YouTube Music and a configured binimum/hifi-api TIDAL gateway"]
async fn decodes_selected_recording_to_eof_via_tidal_gateway() {
    let gateway = std::env::var("KAZZU_TIDAL_GATEWAY_URL")
        .expect("set KAZZU_TIDAL_GATEWAY_URL to an HTTPS binimum/hifi-api gateway");
    let title = std::env::var("KAZZU_TEST_TITLE").unwrap_or_else(|_| "ILY, Ramona!!!".into());
    let artist = std::env::var("KAZZU_TEST_ARTIST").unwrap_or_else(|_| "MIDI Bunny".into());

    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(YouTubeMusicProvider::new().await.unwrap()));
    registry.register(Arc::new(TidalHifiProvider::new(gateway).unwrap()));

    let report = registry
        .search(&SearchQuery::new(format!("{artist} {title}")))
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let selected = report
        .results
        .tracks
        .iter()
        .find(|track| {
            track.title.eq_ignore_ascii_case(&title)
                && track
                    .artists
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&artist))
        })
        .expect("catalogue must contain the selected artist and title");
    let expected = selected.duration.expect("duration required");

    let lookup = registry.sources_for(selected).await;
    assert!(lookup.failures.is_empty(), "{:?}", lookup.failures);
    let tidal_sources: Vec<_> = lookup
        .sources
        .into_iter()
        .filter(|track| track.provider == ProviderId::Tidal)
        .collect();
    assert!(
        !tidal_sources.is_empty(),
        "TIDAL gateway did not match {selected:?}"
    );

    let descriptor = registry
        .resolve_with_fallback(selected, &tidal_sources, AudioQuality::Lossless)
        .await
        .expect("resolve a matching FLAC stream");
    assert_eq!(
        descriptor.format.as_ref().map(|f| f.codec.as_str()),
        Some("flac")
    );

    let (decoded, audible) = tokio::task::spawn_blocking(move || {
        let decoder = decode_stream(&descriptor).unwrap();
        let samples_per_sec =
            f64::from(decoder.sample_rate().get()) * f64::from(decoder.channels().get());
        let (count, audible) = decoder.fold((0u64, false), |(count, audible), sample| {
            (count + 1, audible || sample.abs() > 0.001)
        });
        (
            Duration::from_secs_f64(count as f64 / samples_per_sec),
            audible,
        )
    })
    .await
    .unwrap();
    assert!(
        audible && decoded.abs_diff(expected) <= Duration::from_secs(2),
        "decoded {decoded:?}, expected {expected:?}"
    );
}
