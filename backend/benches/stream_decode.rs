use std::{error::Error, io::Cursor, time::Instant};

use axum::{Router, routing::get};
use bytes::Bytes;
use kazzu_backend::{StreamDescriptor, decode_stream};
use rodio::Source;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const SECONDS: u32 = 30;

fn main() -> Result<(), Box<dyn Error>> {
    // Generated fixture. The server buffers it locally; the decoder only reads HTTP.
    let mut fixture = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut fixture,
        hound::WavSpec {
            channels: CHANNELS,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    let sample_count = u64::from(SAMPLE_RATE * SECONDS) * u64::from(CHANNELS);
    for _ in 0..sample_count {
        writer.write_sample(8_192_i16)?;
    }
    writer.finalize()?;
    let fixture = Bytes::from(fixture.into_inner());
    let length = fixture.len() as u64;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))?;
    let url = format!("http://{}/audio.wav", listener.local_addr()?);
    let server = runtime.spawn(async move {
        let app = Router::new().route(
            "/audio.wav",
            get(move || {
                let fixture = fixture.clone();
                async move { fixture }
            }),
        );
        axum::serve(listener, app).await
    });

    let stream = StreamDescriptor {
        url,
        headers: vec![],
        format: None,
        advertised_quality: None,
        content_length_bytes: Some(length),
    };
    let start = Instant::now();
    let mut decoder = decode_stream(&stream)?;
    let opened = start.elapsed();
    assert_eq!(decoder.sample_rate().get(), SAMPLE_RATE);
    assert_eq!(decoder.channels().get(), CHANNELS);
    assert!(decoder.next().is_some());
    let first_sample = start.elapsed();
    let decode_start = Instant::now();
    let decoded = 1 + decoder.map(std::hint::black_box).count() as u64;
    let decode_time = decode_start.elapsed();
    assert_eq!(
        decoded, sample_count,
        "benchmark must decode the whole fixture"
    );
    println!("HTTP + decoder initialization: {opened:?}");
    println!("First decoded sample: {first_sample:?}");
    println!(
        "Decoded {decoded} samples in {decode_time:?} ({:.1}× real time)",
        f64::from(SECONDS) / decode_time.as_secs_f64()
    );
    server.abort();
    Ok(())
}
