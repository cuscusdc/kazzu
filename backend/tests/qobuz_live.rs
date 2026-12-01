use kazzu_backend::{Provider, QobuzProvider, SearchQuery};

/// Opt in with `QOBUZ_APP_ID=<Qobuz-issued ID> cargo test --test qobuz_live -- --ignored`.
/// A simulated or unauthorized ID is expected to be rejected by Qobuz; this
/// contract check must be rerun once Kazzu has an issued partner App ID.
#[tokio::test]
#[ignore = "requires a Qobuz App ID issued to Kazzu; run explicitly with --ignored"]
async fn live_qobuz_catalogue_contract() {
    let app_id =
        std::env::var("QOBUZ_APP_ID").expect("set QOBUZ_APP_ID to an App ID issued to Kazzu");
    let provider = QobuzProvider::new(app_id).expect("valid Qobuz App ID header");
    let results = provider
        .search(&SearchQuery::new("Björk"))
        .await
        .expect("Qobuz partner catalogue request");
    assert!(
        !results.tracks.is_empty() || !results.albums.is_empty() || !results.artists.is_empty(),
        "Qobuz returned no catalogue results for a known artist"
    );
    assert!(!provider.capabilities().streaming);
}

/// Exercises the same catalogue selection and matching path as the app. The
/// registry contains exactly one audio provider, so a fallback cannot make a
/// failed Qobuz check appear successful.
#[tokio::test]
#[ignore = "requires live YouTube Music and credentials for a Qobuz-compatible mirror"]
async fn decodes_selected_recording_to_eof_via_qobuz_mirror() {
    use kazzu_backend::{
        AudioQuality, ProviderId, ProviderRegistry, QobuzMirrorProvider, YouTubeMusicProvider,
        decode_stream,
    };
    use rodio::Source;
    use std::{sync::Arc, time::Duration};

    let endpoint = std::env::var("KAZZU_QOBUZ_MIRROR_URL").expect("configure mirror URL");
    let key = std::env::var("KAZZU_QOBUZ_MIRROR_KEY").expect("configure mirror key");
    let title = std::env::var("KAZZU_TEST_TITLE").unwrap_or_else(|_| "ILY, Ramona!!!".into());
    let artist = std::env::var("KAZZU_TEST_ARTIST").unwrap_or_else(|_| "MIDI Bunny".into());
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(YouTubeMusicProvider::new().await.unwrap()));
    registry.register(Arc::new(QobuzMirrorProvider::new(endpoint, key).unwrap()));
    let report = registry
        .search(&SearchQuery::new(format!("{artist} {title}")))
        .await;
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
    assert!(
        lookup
            .sources
            .iter()
            .any(|track| track.provider == ProviderId::Qobuz)
    );
    let descriptor = registry
        .resolve_with_fallback(selected, &lookup.sources, AudioQuality::Lossless)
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
