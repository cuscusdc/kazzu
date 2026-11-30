use std::time::Duration;

use kazzu_backend::{AudioQuality, BilibiliProvider, Provider, decode_stream};
use rodio::Source;

#[tokio::test]
#[ignore = "requires the live Bilibili metadata API and public audio CDN"]
async fn looks_up_and_decodes_complete_bilibili_audio() {
    let provider = BilibiliProvider::new().unwrap();
    let metadata = provider.audio_metadata(777_180).await.unwrap();
    assert_eq!(metadata.track.id, "777180");
    assert!(!metadata.track.title.is_empty());
    let expected = metadata.track.duration.unwrap();
    let descriptor = provider
        .resolve(&metadata.track, AudioQuality::Original)
        .await
        .unwrap();
    assert!(descriptor.url.starts_with("https://"));
    let (duration, non_silent) = tokio::task::spawn_blocking(move || {
        // Display a redacted error if the provider rejects the temporary URL.
        let decoder = decode_stream(&descriptor).unwrap_or_else(|error| match error {
            kazzu_backend::BackendError::Network(error) => panic!("{}", error.without_url()),
            other => panic!("{other}"),
        });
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
