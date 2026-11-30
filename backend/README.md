# Kazzu backend (standalone)

Independent Rust crate for in-process use by a future frontend. It does not
depend on the existing `crates/kazzu-*` implementation or any UI crate.

## Current implementation

- Provider trait and normalized track, album, artist, audio-format and quality types.
- Registry with capability reporting, bounded parallel search and per-provider timeouts.
- Partial search results: one provider error or timeout does not discard successful results.
- Shared reqwest client using rustls, connection reuse, connect/request timeouts and HTTP Range seeking.
- Progressive response body as `Stream<Item = Bytes>`; it does not collect the full audio file into RAM.
- Local HTTP E2E test for incremental body delivery and Range request behavior.

## Provider status

No commercial or user requested music-source adapter is implemented in this
crate yet. Provider IDs are type identifiers, not claims of support. Adapters
must use documented/authorized access, must not bypass authentication, DRM,
subscriptions or provider policy, and need fixture tests plus explicitly
opt-in live tests before being listed as ready. This is not yet an end-user
music player backend: there is no real catalog provider, decoder/output engine,
authentication vault, metadata cache, or integration with the Kazzu UI.

TIDAL playback is constrained to the official, unmodified Player SDK by its
developer terms. Spotify's official playback routes require Premium and have
platform policy constraints; Apple Music playback is exposed through MusicKit.
Those service-specific SDK constraints do not currently map to a generic Rust
audio source, so no adapter is enabled here.

## Build and test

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
