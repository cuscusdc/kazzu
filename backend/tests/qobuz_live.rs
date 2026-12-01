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
