//! Local decoding and output. Network reads happen lazily in a blocking
//! reader; the audio file is never copied into a full-file memory buffer.

use std::{
    io::{self, BufReader, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};
use rodio::{
    ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source,
    source::SeekError,
};

use crate::{BackendError, Result, StreamDescriptor};

type SharedErrorSlot = Arc<Mutex<Option<String>>>;
type BlockingDecoder = Decoder<BufReader<SharedReader>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Buffering,
    Failed,
    Finished,
}

/// Decodes and plays one progressive HTTP(S) source through the system's
/// default output device. Network reads and decoding run on a worker and feed
/// a fixed-size lock-free ring buffer; the CPAL callback only consumes samples.
/// Create this from a worker thread, not the UI thread: opening and initial
/// buffer fill perform blocking reads.
pub struct AudioPlayer {
    _output: MixerDeviceSink,
    player: Player,
    cancel: Arc<AtomicBool>,
    buffering: Arc<AtomicBool>,
    failure: SharedErrorSlot,
    samples_played: Arc<AtomicU64>,
    samples_per_second: u64,
    _worker: JoinHandle<()>,
}

impl AudioPlayer {
    pub fn open(stream: &StreamDescriptor) -> Result<Self> {
        let reader = HttpRangeReader::open(stream)?;
        let (decoder, read_error) = decoder_with_read_error(reader, stream)?;
        let channels = decoder.channels();
        let sample_rate = decoder.sample_rate();
        let duration = decoder.total_duration();
        let (producer, consumer) = HeapRb::<StampedSample>::new(PLAYBACK_RING_SAMPLES).split();
        let (commands, command_rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let finished_generation = Arc::new(AtomicU32::new(0));
        let buffering = Arc::new(AtomicBool::new(true));
        let player_buffering = Arc::clone(&buffering);
        let samples_played = Arc::new(AtomicU64::new(0));
        let failure = Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker_cancel = Arc::clone(&cancel);
        let worker_ended = Arc::clone(&ended);
        let worker_finished_generation = Arc::clone(&finished_generation);
        let worker_failure = Arc::clone(&failure);
        let worker = thread::Builder::new()
            .name("kazzu-audio-decode".into())
            .spawn(move || {
                decode_worker(
                    decoder,
                    DecodeWorkerContext {
                        producer,
                        commands: command_rx,
                        cancel: worker_cancel,
                        ended: worker_ended,
                        finished_generation: worker_finished_generation,
                        failure: worker_failure,
                        read_error: Some(read_error),
                        ready: ready_tx,
                    },
                );
            })
            .map_err(|error| BackendError::Output(error.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(35)) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                cancel.store(true, Ordering::Release);
                return Err(BackendError::Decode(error));
            }
            Err(error) => {
                cancel.store(true, Ordering::Release);
                return Err(BackendError::Unavailable(format!(
                    "timed out waiting for the audio buffer to fill: {error}"
                )));
            }
        }
        let output = match DeviceSinkBuilder::open_default_sink() {
            Ok(output) => output,
            Err(error) => {
                cancel.store(true, Ordering::Release);
                return Err(BackendError::Output(error.to_string()));
            }
        };
        let player = Player::connect_new(output.mixer());
        player.append(PrefetchedSource {
            consumer,
            commands: commands.clone(),
            cancel: Arc::clone(&cancel),
            ended,
            finished_generation,
            buffering,
            samples_played: Arc::clone(&samples_played),
            current_generation: 0,
            channels,
            sample_rate,
            duration,
        });
        Ok(Self {
            _output: output,
            player,
            cancel,
            buffering: player_buffering,
            failure,
            samples_played,
            samples_per_second: u64::from(channels.get()) * u64::from(sample_rate.get()),
            _worker: worker,
        })
    }

    pub fn pause(&self) {
        self.player.pause();
    }
    pub fn play(&self) {
        self.player.play();
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
        self.player.stop();
    }
    pub fn set_volume(&self, volume: f32) {
        if volume.is_finite() {
            self.player.set_volume(volume.clamp(0.0, 1.0));
        }
    }

    pub fn seek(&self, position: Duration) -> Result<()> {
        // The source queues the request for the decoder worker and clears stale
        // samples; the output callback never waits for network I/O.
        self.player
            .try_seek(position)
            .map_err(|error| BackendError::Provider(error.to_string()))
    }

    pub fn position(&self) -> Duration {
        let samples = self.samples_played.load(Ordering::Relaxed);
        let seconds = samples / self.samples_per_second;
        let nanos = u128::from(samples % self.samples_per_second) * 1_000_000_000
            / u128::from(self.samples_per_second);
        Duration::new(seconds, nanos as u32)
    }

    pub fn status(&self) -> PlaybackStatus {
        if self
            .failure
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .is_some()
        {
            PlaybackStatus::Failed
        } else if self.player.empty() {
            PlaybackStatus::Finished
        } else if self.player.is_paused() {
            PlaybackStatus::Paused
        } else if self.cancel.load(Ordering::Acquire) {
            PlaybackStatus::Finished
        } else if self.buffering.load(Ordering::Acquire) {
            PlaybackStatus::Buffering
        } else {
            PlaybackStatus::Playing
        }
    }

    pub fn error(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.player.stop();
    }
}

/// Opens a streaming decoder without an audio device. Useful for visualizers,
/// custom output sinks, and tests. Call it from a blocking worker thread.
pub fn decode_stream(
    stream: &StreamDescriptor,
) -> Result<impl rodio::Source<Item = f32> + Send + 'static> {
    let reader = HttpRangeReader::open(stream)?;
    decoder(reader, stream)
}

const PLAYBACK_RING_SAMPLES: usize = 32_768;
const PREFILL_SAMPLES: usize = 8_192;

#[derive(Clone, Copy)]
struct StampedSample {
    generation: u32,
    sample: f32,
}

enum DecodeCommand {
    Seek { generation: u32, position: Duration },
}

struct DecodeWorkerContext {
    producer: HeapProd<StampedSample>,
    commands: Receiver<DecodeCommand>,
    cancel: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
    finished_generation: Arc<AtomicU32>,
    failure: SharedErrorSlot,
    read_error: Option<SharedErrorSlot>,
    ready: SyncSender<std::result::Result<(), String>>,
}

struct PrefetchedSource {
    consumer: HeapCons<StampedSample>,
    commands: SyncSender<DecodeCommand>,
    cancel: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
    finished_generation: Arc<AtomicU32>,
    buffering: Arc<AtomicBool>,
    samples_played: Arc<AtomicU64>,
    current_generation: u32,
    channels: ChannelCount,
    sample_rate: SampleRate,
    duration: Option<Duration>,
}

impl PrefetchedSource {
    fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
            && self.finished_generation.load(Ordering::Relaxed) == self.current_generation
    }
}

impl Iterator for PrefetchedSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(frame) = self.consumer.try_pop() {
                if frame.generation == self.current_generation {
                    self.samples_played.fetch_add(1, Ordering::Relaxed);
                    self.buffering.store(false, Ordering::Release);
                    return Some(frame.sample);
                }
                continue;
            }
            if self.has_ended() || self.cancel.load(Ordering::Acquire) {
                self.buffering.store(false, Ordering::Release);
                return None;
            }
            self.buffering.store(true, Ordering::Release);
            return Some(0.0);
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, None)
    }
}

impl Source for PrefetchedSource {
    fn current_span_len(&self) -> Option<usize> {
        if self.has_ended() && self.consumer.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    fn try_seek(&mut self, position: Duration) -> std::result::Result<(), SeekError> {
        let position = self
            .duration
            .map_or(position, |duration| position.min(duration));
        let generation = self.current_generation.wrapping_add(1);
        self.commands
            .try_send(DecodeCommand::Seek {
                generation,
                position,
            })
            .map_err(|error| {
                SeekError::Other(Arc::new(io::Error::other(format!(
                    "decoder seek queue unavailable: {error}"
                ))))
            })?;
        self.current_generation = generation;
        let samples_per_second =
            u128::from(self.channels.get()) * u128::from(self.sample_rate.get());
        let offset = position.as_nanos() * samples_per_second / 1_000_000_000;
        self.samples_played
            .store(u64::try_from(offset).unwrap_or(u64::MAX), Ordering::Relaxed);
        self.buffering.store(true, Ordering::Release);
        Ok(())
    }
}

fn decode_worker<S>(mut decoder: S, context: DecodeWorkerContext)
where
    S: Source<Item = f32> + Send + 'static,
{
    let DecodeWorkerContext {
        mut producer,
        commands,
        cancel,
        ended,
        finished_generation,
        failure,
        read_error,
        ready,
    } = context;
    let mut generation = 0;
    let mut prefilled = 0;
    let mut announced_ready = false;

    'decode: loop {
        if cancel.load(Ordering::Acquire) {
            ended.store(true, Ordering::Release);
            return;
        }
        match commands.try_recv() {
            Ok(DecodeCommand::Seek {
                generation: next,
                position,
            }) => match decoder.try_seek(position) {
                Ok(()) => generation = next,
                Err(error) => {
                    *failure.lock().unwrap_or_else(|poison| poison.into_inner()) =
                        Some(error.to_string());
                    finished_generation.store(next, Ordering::Relaxed);
                    ended.store(true, Ordering::Release);
                    return;
                }
            },
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {}
        }

        let Some(sample) = decoder.next() else {
            finished_generation.store(generation, Ordering::Relaxed);
            ended.store(true, Ordering::Release);
            let stream_error = read_error.as_ref().and_then(|error| {
                error
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .clone()
            });
            if let Some(error) = stream_error.as_deref() {
                *failure.lock().unwrap_or_else(|poison| poison.into_inner()) =
                    Some(format!("stream read failed: {error}"));
                if !announced_ready {
                    let _ = ready.send(Err(format!("audio stream read failed: {error}")));
                }
                return;
            }
            if !announced_ready {
                let startup = if prefilled == 0 {
                    Err("audio source contains no decodable samples".to_owned())
                } else {
                    Ok(())
                };
                let _ = ready.send(startup);
            }
            loop {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                match commands.recv_timeout(Duration::from_millis(50)) {
                    Ok(DecodeCommand::Seek {
                        generation: next,
                        position,
                    }) => match decoder.try_seek(position) {
                        Ok(()) => {
                            generation = next;
                            ended.store(false, Ordering::Release);
                            continue 'decode;
                        }
                        Err(error) => {
                            *failure.lock().unwrap_or_else(|poison| poison.into_inner()) =
                                Some(error.to_string());
                            finished_generation.store(next, Ordering::Relaxed);
                            ended.store(true, Ordering::Release);
                            return;
                        }
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        };

        let mut framed = StampedSample { generation, sample };
        loop {
            if cancel.load(Ordering::Acquire) {
                ended.store(true, Ordering::Release);
                return;
            }
            match producer.try_push(framed) {
                Ok(()) => break,
                Err(sample) => {
                    framed = sample;
                    match commands.try_recv() {
                        Ok(DecodeCommand::Seek {
                            generation: next,
                            position,
                        }) => match decoder.try_seek(position) {
                            Ok(()) => {
                                generation = next;
                                continue 'decode;
                            }
                            Err(error) => {
                                *failure.lock().unwrap_or_else(|poison| poison.into_inner()) =
                                    Some(error.to_string());
                                finished_generation.store(next, Ordering::Relaxed);
                                ended.store(true, Ordering::Release);
                                return;
                            }
                        },
                        Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                            thread::sleep(Duration::from_millis(2));
                        }
                    }
                }
            }
        }
        prefilled += 1;
        if !announced_ready && prefilled >= PREFILL_SAMPLES {
            let _ = ready.send(Ok(()));
            announced_ready = true;
        }
    }
}

fn decoder(reader: HttpRangeReader, stream: &StreamDescriptor) -> Result<BlockingDecoder> {
    decoder_with_read_error(reader, stream).map(|(decoder, _)| decoder)
}

fn decoder_with_read_error(
    reader: HttpRangeReader,
    stream: &StreamDescriptor,
) -> Result<(BlockingDecoder, SharedErrorSlot)> {
    let read_error = Arc::new(Mutex::new(None));
    let shared = SharedReader {
        inner: Mutex::new(reader),
        read_error: Arc::clone(&read_error),
    };
    let mut builder = Decoder::builder()
        .with_data(BufReader::with_capacity(64 * 1024, shared))
        // A Range request is the only reliable way to learn whether a server
        // supports seeking; Accept-Ranges is often omitted even when it does.
        // HttpRangeReader probes on seek and leaves its current body untouched
        // when the server refuses or misreports that range.
        .with_seekable(true)
        .with_gapless(true);
    if let Some(length) = stream.content_length_bytes {
        builder = builder.with_byte_len(length);
    }
    if let Some(format) = &stream.format {
        builder = builder.with_hint(&format.codec);
    }
    let decoder = builder
        .build()
        .map_err(|error| BackendError::Decode(error.to_string()))?;
    Ok((decoder, read_error))
}

struct SharedReader {
    inner: Mutex<HttpRangeReader>,
    read_error: Arc<Mutex<Option<String>>>,
}

impl Read for SharedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let result = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .read(buffer);
        match &result {
            Ok(_) => {
                *self
                    .read_error
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = None
            }
            Err(error) => {
                *self
                    .read_error
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = Some(error.to_string())
            }
        }
        result
    }
}

impl Seek for SharedReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let result = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .seek(position);
        if let Err(error) = &result {
            *self
                .read_error
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(error.to_string());
        }
        result
    }
}

struct HttpRangeReader {
    client: reqwest::blocking::Client,
    url: reqwest::Url,
    headers: Vec<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    credentialed: bool,
    response: Option<reqwest::blocking::Response>,
    position: u64,
    length: Option<u64>,
    eof: bool,
}

impl HttpRangeReader {
    fn open(stream: &StreamDescriptor) -> Result<Self> {
        let url = reqwest::Url::parse(&stream.url)
            .map_err(|error| BackendError::InvalidUrl(error.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(BackendError::InvalidUrl("only HTTP(S) is supported".into()));
        }
        let credentialed = stream
            .headers
            .iter()
            .any(|(name, _)| crate::provider::is_sensitive_header(name));
        let headers = stream
            .headers
            .iter()
            .map(|(name, value)| {
                let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                    .map_err(|error| BackendError::InvalidUrl(error.to_string()))?;
                let mut value = reqwest::header::HeaderValue::from_str(value)
                    .map_err(|error| BackendError::InvalidUrl(error.to_string()))?;
                if crate::provider::is_sensitive_header(name.as_str()) {
                    value.set_sensitive(true);
                }
                Ok((name, value))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut builder = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(2);
        if credentialed {
            builder = builder.redirect(reqwest::redirect::Policy::none());
        }
        let client = builder.build()?;
        let mut reader = Self {
            client,
            url,
            headers,
            credentialed,
            response: None,
            position: 0,
            length: stream.content_length_bytes,
            eof: false,
        };
        reader.open_at(0, false)?;
        Ok(reader)
    }

    fn open_at(&mut self, offset: u64, require_range: bool) -> Result<()> {
        let mut request = self.client.get(self.url.clone());
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if require_range || offset > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let response = request.send().map_err(|error| {
            if self.credentialed {
                BackendError::Provider("credentialed stream request failed".into())
            } else {
                BackendError::Network(error.without_url())
            }
        })?;
        if self.credentialed && response.status().is_redirection() {
            return Err(BackendError::Provider(
                "credentialed stream redirect refused".into(),
            ));
        }
        let response = response.error_for_status().map_err(|error| {
            if self.credentialed {
                BackendError::Provider("credentialed stream returned an HTTP error".into())
            } else {
                BackendError::Network(error.without_url())
            }
        })?;
        if require_range && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(BackendError::Provider(
                "audio host did not honor range seeking".into(),
            ));
        }
        if require_range {
            let range_start = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_content_range_start);
            if range_start != Some(offset) {
                return Err(BackendError::Provider(
                    "audio host returned an invalid range start".into(),
                ));
            }
        }
        let content_range_total = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_content_range_total);
        if let Some(total) = content_range_total {
            self.length = Some(total);
        } else if self.length.is_none() {
            self.length = response.content_length().map(|length| {
                if offset > 0 {
                    length.saturating_add(offset)
                } else {
                    length
                }
            });
        }
        self.response = Some(response);
        self.position = offset;
        self.eof = false;
        Ok(())
    }
}

impl Read for HttpRangeReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.eof {
            return Ok(0);
        }
        if self.response.is_none() {
            self.open_at(self.position, false)
                .map_err(io::Error::other)?;
        }
        let result = self.response.as_mut().expect("opened above").read(buffer);
        match result {
            Ok(0) => {
                self.eof = true;
                self.response = None;
                Ok(0)
            }
            Ok(count) => {
                self.position = self.position.saturating_add(count as u64);
                Ok(count)
            }
            Err(error) => {
                self.response = None;
                if self.credentialed {
                    Err(io::Error::other("credentialed stream read failed"))
                } else {
                    Err(error)
                }
            }
        }
    }
}

impl Seek for HttpRangeReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(offset) => self
                .position
                .checked_add_signed(offset)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?,
            SeekFrom::End(offset) => self
                .length
                .and_then(|length| length.checked_add_signed(offset))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "length unknown for end-relative seek",
                    )
                })?,
        };
        if self.length.is_some_and(|length| target > length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek past end of stream",
            ));
        }
        if target == self.position {
            return Ok(target);
        }
        if self.length == Some(target) {
            self.position = target;
            self.eof = true;
            self.response = None;
            return Ok(target);
        }
        // Validate the response before replacing the current body or offset.
        // This keeps ignored/malformed ranges from corrupting forward playback.
        self.open_at(target, true).map_err(io::Error::other)?;
        Ok(target)
    }
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    value
        .strip_prefix("bytes ")?
        .split_once('/')?
        .1
        .parse()
        .ok()
}

fn parse_content_range_start(value: &str) -> Option<u64> {
    value
        .strip_prefix("bytes ")?
        .split_once('-')?
        .0
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router, body::Body, extract::State, http::HeaderMap, response::Response, routing::get,
    };
    use bytes::Bytes;

    async fn ranged_audio(State(data): State<Bytes>, headers: HeaderMap) -> Response {
        let range = headers
            .get(reqwest::header::RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("bytes="))
            .and_then(|value| value.strip_suffix('-'))
            .and_then(|value| value.parse::<usize>().ok());
        let start = range.unwrap_or(0).min(data.len());
        let status = if range.is_some() {
            reqwest::StatusCode::PARTIAL_CONTENT
        } else {
            reqwest::StatusCode::OK
        };
        let mut response = Response::builder()
            .status(status)
            .header(reqwest::header::CONTENT_LENGTH, data.len() - start);
        if range.is_some() {
            response = response.header(
                reqwest::header::CONTENT_RANGE,
                format!(
                    "bytes {start}-{}/{total}",
                    data.len() - 1,
                    total = data.len()
                ),
            );
        }
        response.body(Body::from(data.slice(start..))).unwrap()
    }

    async fn wrong_range_start(State(data): State<Bytes>, headers: HeaderMap) -> Response {
        let start = headers
            .get(reqwest::header::RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("bytes="))
            .and_then(|value| value.strip_suffix('-'))
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0)
            .min(data.len());
        Response::builder()
            .status(reqwest::StatusCode::PARTIAL_CONTENT)
            .header(reqwest::header::CONTENT_LENGTH, data.len() - start)
            .header(
                reqwest::header::CONTENT_RANGE,
                format!(
                    "bytes {}-{}/{total}",
                    start + 1,
                    data.len() - 1,
                    total = data.len()
                ),
            )
            .body(Body::from(data.slice(start..)))
            .unwrap()
    }

    #[tokio::test]
    async fn blocking_reader_refuses_credentialed_redirect_without_forwarding_headers() {
        use axum::{http::StatusCode, response::IntoResponse};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let target_hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&target_hits);
        let app = Router::new()
            .route(
                "/redirect",
                get(|headers: HeaderMap| async move {
                    assert_eq!(
                        headers.get("x-auth-token").unwrap(),
                        "Bearer unit-test-only"
                    );
                    (StatusCode::FOUND, [("location", "./target")]).into_response()
                }),
            )
            .route(
                "/target",
                get(move || {
                    let seen = Arc::clone(&seen);
                    async move {
                        seen.fetch_add(1, Ordering::SeqCst);
                        "should not be requested"
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let descriptor = StreamDescriptor {
            url: format!("http://{address}/redirect"),
            headers: vec![("X-Auth-Token".into(), "Bearer unit-test-only".into())],
            format: None,
            advertised_quality: None,
            content_length_bytes: None,
        };
        let error = tokio::task::spawn_blocking(move || {
            HttpRangeReader::open(&descriptor)
                .err()
                .expect("redirect must fail")
                .to_string()
        })
        .await
        .unwrap();
        assert!(error.contains("redirect refused"));
        assert_eq!(target_hits.load(Ordering::SeqCst), 0);
        server.abort();
    }

    #[test]
    fn parses_range_total() {
        assert_eq!(parse_content_range_total("bytes 10-19/100"), Some(100));
        assert_eq!(parse_content_range_total("bytes 10-19/*"), None);
        assert_eq!(parse_content_range_total("invalid"), None);
    }

    #[test]
    fn decode_worker_prefills_and_seeks_off_the_audio_callback() {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for _ in 0..2_400 {
            writer.write_sample(8192_i16).unwrap();
        }
        for _ in 0..2_400 {
            writer.write_sample(16_384_i16).unwrap();
        }
        writer.finalize().unwrap();
        let decoder = Decoder::builder()
            .with_data(BufReader::new(std::io::Cursor::new(cursor.into_inner())))
            .with_seekable(true)
            .build()
            .unwrap();
        let channels = decoder.channels();
        let sample_rate = decoder.sample_rate();
        let duration = decoder.total_duration();
        let (producer, consumer) = HeapRb::<StampedSample>::new(PLAYBACK_RING_SAMPLES).split();
        let (commands, command_rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let finished_generation = Arc::new(AtomicU32::new(0));
        let buffering = Arc::new(AtomicBool::new(true));
        let samples_played = Arc::new(AtomicU64::new(0));
        let failure = Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker_cancel = Arc::clone(&cancel);
        let worker_ended = Arc::clone(&ended);
        let worker_finished_generation = Arc::clone(&finished_generation);
        let worker_failure = Arc::clone(&failure);
        let worker = thread::spawn(move || {
            decode_worker(
                decoder,
                DecodeWorkerContext {
                    producer,
                    commands: command_rx,
                    cancel: worker_cancel,
                    ended: worker_ended,
                    finished_generation: worker_finished_generation,
                    failure: worker_failure,
                    read_error: None,
                    ready: ready_tx,
                },
            );
        });
        ready_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        let mut source = PrefetchedSource {
            consumer,
            commands,
            cancel: Arc::clone(&cancel),
            ended: Arc::clone(&ended),
            finished_generation,
            buffering,
            samples_played: Arc::clone(&samples_played),
            current_generation: 0,
            channels,
            sample_rate,
            duration,
        };
        assert!((source.next().unwrap() - 0.25).abs() < 0.01);
        assert_eq!(samples_played.load(Ordering::Relaxed), 1);
        source.try_seek(Duration::from_millis(400)).unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let sought_sample = loop {
            if let Some(sample) = source.next()
                && sample != 0.0
            {
                break sample;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "seek did not refill audio"
            );
            thread::sleep(Duration::from_millis(2));
        };
        assert!((sought_sample - 0.5).abs() < 0.01);
        assert_eq!(samples_played.load(Ordering::Relaxed), 3_201);

        cancel.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn buffering_silence_does_not_advance_position() {
        let (mut producer, consumer) = HeapRb::<StampedSample>::new(2).split();
        let (commands, _receiver) = mpsc::sync_channel(1);
        let samples_played = Arc::new(AtomicU64::new(0));
        let mut source = PrefetchedSource {
            consumer,
            commands,
            cancel: Arc::new(AtomicBool::new(false)),
            ended: Arc::new(AtomicBool::new(false)),
            finished_generation: Arc::new(AtomicU32::new(0)),
            buffering: Arc::new(AtomicBool::new(false)),
            samples_played: Arc::clone(&samples_played),
            current_generation: 0,
            channels: ChannelCount::new(1).unwrap(),
            sample_rate: SampleRate::new(8_000).unwrap(),
            duration: None,
        };
        assert_eq!(source.next(), Some(0.0));
        assert!(source.buffering.load(Ordering::Acquire));
        assert_eq!(samples_played.load(Ordering::Relaxed), 0);

        assert!(
            producer
                .try_push(StampedSample {
                    generation: 0,
                    sample: 0.0
                })
                .is_ok()
        );
        assert_eq!(source.next(), Some(0.0));
        assert!(!source.buffering.load(Ordering::Acquire));
        assert_eq!(samples_played.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn blocking_reader_seeks_with_http_range() {
        let data = Bytes::from((0..128).collect::<Vec<u8>>());
        let app = Router::new()
            .route("/audio", get(ranged_audio))
            .with_state(data.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await
                .unwrap();
        });
        let descriptor = StreamDescriptor {
            url: format!("http://{address}/audio"),
            headers: Vec::new(),
            format: None,
            advertised_quality: None,
            content_length_bytes: None,
        };

        tokio::task::spawn_blocking(move || {
            let mut reader = HttpRangeReader::open(&descriptor).unwrap();
            let mut initial = [0; 4];
            reader.read_exact(&mut initial).unwrap();
            assert_eq!(initial, [0, 1, 2, 3]);
            assert_eq!(reader.seek(SeekFrom::Start(100)).unwrap(), 100);
            let mut sought = [0; 4];
            reader.read_exact(&mut sought).unwrap();
            assert_eq!(sought, [100, 101, 102, 103]);
            assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 128);
            let mut eof = [0; 1];
            assert_eq!(reader.read(&mut eof).unwrap(), 0);
        })
        .await
        .unwrap();

        let _ = shutdown_tx.send(());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejected_misreported_range_preserves_the_active_body() {
        let data = Bytes::from((0..128).collect::<Vec<u8>>());
        let app = Router::new()
            .route("/audio", get(wrong_range_start))
            .with_state(data);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let descriptor = StreamDescriptor {
            url: format!("http://{address}/audio"),
            headers: Vec::new(),
            format: None,
            advertised_quality: None,
            content_length_bytes: Some(128),
        };

        tokio::task::spawn_blocking(move || {
            let mut reader = HttpRangeReader::open(&descriptor).unwrap();
            let mut initial = [0; 4];
            reader.read_exact(&mut initial).unwrap();
            assert_eq!(initial, [0, 1, 2, 3]);
            assert!(reader.seek(SeekFrom::Start(100)).is_err());
            let mut following = [0; 4];
            reader.read_exact(&mut following).unwrap();
            assert_eq!(following, [4, 5, 6, 7]);
        })
        .await
        .unwrap();

        server.abort();
    }
}
