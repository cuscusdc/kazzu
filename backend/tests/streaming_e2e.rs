use std::convert::Infallible;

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
use kazzu_backend::{AudioFormat, StreamDescriptor, StreamingClient};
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
