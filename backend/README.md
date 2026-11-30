# Kazzu backend (standalone)

Independent Rust crate for in-process use by a future frontend. It does not
depend on the existing `crates/kazzu-*` implementation or any UI crate.

## Current implementation

- Provider trait and normalized track, album, artist, audio-format and quality types.
- Registry with capability reporting, bounded parallel search and per-provider timeouts.
- Partial search results: one provider error or timeout does not discard successful results.
- Optional metadata search cache with entry limits, expiry and registry isolation.
- Conservative recording matching and grouping, and ordered resolution fallback for equivalent tracks.
- Shared reqwest client using rustls, connection reuse, connect/request timeouts and HTTP Range seeking.
- Progressive response body as `Stream<Item = Bytes>`; it does not collect the full audio file into RAM.
- Local decode and output using rodio/CPAL, with play/pause/stop/seek/volume/status controls. A decode worker fills a fixed 32,768-sample lock-free ring buffer; the audio callback does no network reads or decoding.
- NetEase experimental adapter: direct public web search and free-track URL resolution, tested with mocks; live search returned an unsupported response and live playback has not been validated. Opt in by registering `NetEaseProvider`.
- Deezer experimental adapter: public track, album and artist search; full-track playback is unavailable.
- Internet Archive adapter: metadata search, uploader-declared open-license filtering, original-file resolution and progressive stream delivery.
- A runnable terminal example that searches, lets a user pick a result and plays the progressive stream through the default audio device.
- E2E coverage for provider search → resolution → streamed bytes → decoded PCM, plus local HTTP Range/seek behavior.

## Provider status

Internet Archive is enabled by `ProviderRegistry::with_internet_archive()`. It
only returns audio items whose metadata declares CC0/public-domain, CC BY or CC
BY-SA, and resolves only files marked as originals. The license declaration
comes from the uploader and is not independently verified by Internet Archive
or this software; users should inspect the license and attribution before use.
The adapter uses the documented [Advanced Search API](https://doc-tools.readthedocs.io/en/ia-test-gsod/item-search-apis.html)
and [Item Metadata API](https://doc-tools.readthedocs.io/en/ia-test-gsod/metadata.html).

The decoder build enables FLAC, MP3, AAC/MP4, ALAC, Vorbis/Ogg, WAV/PCM,
AIFF and ADPCM. Opus is not enabled in this standalone decoder yet. Decoded PCM
is sent to the OS audio device as `f32`, so bit-perfect output is not promised;
the device/backend chooses the final output format and sample rate. Audio
hardware can be unavailable, and that error must be shown to the user. Linux
builds require ALSA development files (`libasound2-dev`).

Deezer search can be enabled with `ProviderRegistry::with_public_catalogs()`; it does not provide full-track streaming. NetEase has an experimental opt-in adapter, not verified against live playback. The remaining requested commercial services still have no adapters in this crate.
The default registry reports unregistered services as `Disabled` until an adapter is
implemented and verified: TIDAL, Qobuz, Deezer, Amazon Music, Apple Music,
NetEase Cloud Music, QQ Music, KuGou, Kuwo, Migu, JOOX and Bilibili. Provider
IDs are type identifiers, not claims of support. NetEase protocol behavior was researched from [MoTeam-cn/Music-Api](https://github.com/MoTeam-cn/Music-Api), Apache-2.0; the Rust code is independently implemented. Adapters must use
documented/authorized access and must not bypass authentication, DRM,
subscriptions or provider policy. Authentication storage,
provider-specific lyrics/covers, album/artist search, continuous queue,
prefetch and integration with the Kazzu UI are not implemented yet.

TIDAL playback is constrained to the official, unmodified Player SDK by its
developer terms. Spotify's official playback routes require Premium and have
platform policy constraints; Apple Music playback is exposed through MusicKit.
Those service-specific SDK constraints do not currently map to a generic Rust
audio source, so no adapter is enabled here.

## Build and test

To run the real-source playback example on a computer with an audio output:

```sh
cargo run --manifest-path backend/Cargo.toml --example internet_archive_player -- "Moby Dick"
```

The example searches Internet Archive, displays only results with recognized
license declarations, asks which recording to play and streams the original
file. It needs a working system audio device. It is a diagnostic/demo, not the
Kazzu frontend integration.

Run these commands from the repository root:

```sh
cargo fmt --manifest-path backend/Cargo.toml -- --check
cargo check --manifest-path backend/Cargo.toml --all-targets --locked
cargo clippy --manifest-path backend/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path backend/Cargo.toml --locked
cargo build --manifest-path backend/Cargo.toml --release --locked
```

This crate is a separate Cargo workspace under `backend/`; its lockfile and
commands are independent from the frontend workspace.
