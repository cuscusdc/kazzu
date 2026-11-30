use std::{convert::Infallible, io::Cursor};

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::get,
};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use kazzu_backend::{AudioFormat, StreamDescriptor, StreamingClient, decode_stream};
use tokio::sync::oneshot;

#[derive(Clone)]
struct SeenRange(tokio::sync::mpsc::UnboundedSender<Option<String>>);

async fn audio(State(seen): State<SeenRange>, headers: HeaderMap) -> Response {
    let range = headers
        .get("range")
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    let _ = seen.0.send(range.clone());
    let status = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let chunks = vec![
        Ok::<Bytes, Infallible>(Bytes::from_static(b"first-audio-chunk")),
        Ok::<Bytes, Infallible>(Bytes::from_static(b"second-audio-chunk")),
    ];
    Response::builder()
        .status(status)
        .body(Body::from_stream(stream::iter(chunks)))
        .unwrap()
}

#[tokio::test]
async fn streams_incrementally_and_uses_range_for_seek() {
    let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .route("/audio", get(audio))
        .with_state(SeenRange(seen_tx));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    let client = StreamingClient::new().unwrap();
    let descriptor = StreamDescriptor {
        url: format!("http://{address}/audio"),
        headers: Vec::new(),
        format: Some(AudioFormat {
            codec: "flac".into(),
            sample_rate_hz: Some(96_000),
            bit_depth: Some(24),
            channels: Some(2),
            bitrate_kbps: None,
        }),
        advertised_quality: Some("24-bit/96 kHz".into()),
        content_length_bytes: None,
    };

    let mut body = client.open(&descriptor, None).await.unwrap();
    assert_eq!(seen_rx.recv().await.unwrap(), None);
    let first = body.next().await.unwrap().unwrap();
    assert_eq!(&first[..], b"first-audio-chunk");
    let second = body.next().await.unwrap().unwrap();
    assert_eq!(&second[..], b"second-audio-chunk");
    assert!(body.next().await.is_none());

    let mut seek_body = client.open(&descriptor, Some(1234)).await.unwrap();
    assert_eq!(
        seen_rx.recv().await.unwrap().as_deref(),
        Some("bytes=1234-")
    );
    assert_eq!(
        &seek_body.next().await.unwrap().unwrap()[..],
        b"first-audio-chunk"
    );

    let _ = shutdown_tx.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn splits_large_http_chunks_without_losing_audio_bytes() {
    let data = Bytes::from(vec![42; 1024 * 1024]);
    let expected = data.clone();
    let app = Router::new().route("/large", get(|| async move { data }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    let client = StreamingClient::new().unwrap();
    let descriptor = StreamDescriptor {
        url: format!("http://{address}/large"),
        headers: Vec::new(),
        format: None,
        advertised_quality: None,
        content_length_bytes: Some(expected.len() as u64),
    };
    let mut body = client.open(&descriptor, None).await.unwrap();
    let mut received = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.unwrap();
        assert!(chunk.len() <= 256 * 1024);
        received.extend_from_slice(&chunk);
    }
    assert_eq!(received.as_slice(), expected.as_ref());

    let _ = shutdown_tx.send(());
    server.await.unwrap();
}

async fn wav_file(State(data): State<Bytes>, headers: HeaderMap) -> Response {
    let start = headers
        .get("range")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.strip_suffix('-'))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(data.len());
    let status = if headers.contains_key("range") {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let bytes = data.slice(start..);
    Response::builder()
        .status(status)
        .header("content-length", bytes.len())
        .header("accept-ranges", "bytes")
        .body(Body::from(bytes))
        .unwrap()
}

#[tokio::test]
async fn decodes_progressive_wav_into_pcm_without_audio_hardware() {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
    for _ in 0..512 {
        writer.write_sample(8192_i16).unwrap();
    }
    writer.finalize().unwrap();
    let wav = Bytes::from(cursor.into_inner());
    let length = wav.len() as u64;

    let app = Router::new()
        .route("/track.wav", get(wav_file))
        .with_state(wav);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    let descriptor = StreamDescriptor {
        url: format!("http://{address}/track.wav"),
        headers: Vec::new(),
        format: Some(AudioFormat {
            codec: "pcm".into(),
            sample_rate_hz: Some(44_100),
            bit_depth: Some(16),
            channels: Some(1),
            bitrate_kbps: None,
        }),
        advertised_quality: None,
        content_length_bytes: Some(length),
    };
    let samples = tokio::task::spawn_blocking(move || {
        decode_stream(&descriptor)
            .map(|decoder| decoder.take(16).collect::<Vec<_>>())
            .map_err(|error| error.to_string())
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(samples.len(), 16);
    assert!(samples.iter().all(|sample| (*sample - 0.25).abs() < 0.01));

    let _ = shutdown_tx.send(());
    server.await.unwrap();
}
