use kazzu_backend::{AudioQuality, BilibiliProvider, Provider};

#[tokio::test]
#[ignore = "requires the live Bilibili metadata and audio URL APIs"]
async fn looks_up_and_resolves_live_bilibili_audio() {
    let provider = BilibiliProvider::new().unwrap();
    let metadata = provider.audio_metadata(777_180).await.unwrap();
    assert_eq!(metadata.track.id, "777180");
    assert!(!metadata.track.title.is_empty());
    let stream = provider
        .resolve(&metadata.track, AudioQuality::Original)
        .await
        .unwrap();
    assert!(stream.content_length_bytes.unwrap() > 0);
    assert!(stream.url.starts_with("https://"));
}
