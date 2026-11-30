# Backend boundaries and provider status

The repository is a Rust Cargo workspace. Keep the UI in `crates/kazzu-app`
and backend capabilities in library crates under `crates/`; do not create a
second server process or split this small project into separate repositories.
The backend runs in-process on the user's device.

| Crate | Responsibility | UI dependency |
| --- | --- | --- |
| `kazzu-core` | Domain models, provider contract, playback messages | None |
| `kazzu-audio` | Decode, progressive HTTP/file reads, buffering, output | None |
| `kazzu-library` | Local files, tags, metadata database and search | None |
| `kazzu-ytm` | YouTube Music metadata and stream resolution | None |
| `kazzu-engine` | Provider registry, capability listing and bounded multi-provider search | None |
| `kazzu-app` | Slint screens, view models and platform integration | Slint |

The app can depend on backend crates, but backend crates must not depend on
`kazzu-app`, Slint, or platform UI code. The existing app-specific `Catalog`
still handles YT Music discovery surfaces (home, radio and recommendations);
the generic provider contract and registry cover capability listing and search
today. The engine facade is an initial boundary, not a complete replacement for
the app's current coordinator.

## Provider implementation status

| Source | Status in code | Notes |
| --- | --- | --- |
| Local files | Implemented | Scanner, tags, local SQLite library and playback |
| YouTube Music | Implemented, experimental | Uses an undocumented service interface; may change or stop working. See `docs/research/providers.md` and the ignored live tests. |
| Spotify | Not implemented | A `ProviderKind` placeholder is not an adapter. Only investigate documented, authorized playback paths. |
| TIDAL | Not implemented | No playable adapter is enabled. |
| Qobuz | Not implemented | No playable adapter is enabled. |
| Apple Music, NetEase, QQ Music, KuGou, Kuwo, Migu, JOOX, Bilibili, Amazon Music | Not implemented | No verified adapter or access path in this repository. |

Do not infer playback access from public metadata APIs, third-party instances,
or a repository reference. An adapter is enabled only after its access path,
authentication, subscription requirements, license, and user-visible limits
are documented and tested. Do not bypass DRM, subscriptions, or provider
access controls.

## Search behavior

`kazzu-engine::ProviderRegistry` exposes provider capabilities, bounds the
number of concurrent searches, preserves successful results when a provider
fails, and reports partial failures. Current cross-provider track matching is
intentionally conservative: matching normalized title and artist plus duration
within one second. It preserves explicit version labels and leaves ambiguous
matches separate. ISRC-based matching is a follow-up once ISRC is represented
in the shared model and available from providers.

Per-provider deadlines and cancellation are not in this first increment. A
provider future that never completes can still hold up aggregate search; the
timeout and cancellation contract must be added before wiring this API into the
main UI path.

## Verification and release flow

Create a short-lived branch from `main`, such as `feat/provider-search` or
`fix/audio-seek`. Open a pull request; merge only after the `CI` workflow passes
and the diff has been reviewed. Release workflows remain separate and are not
part of routine feature branches.

The CI suite is deterministic and offline with respect to music services:

```sh
cargo fmt --manifest-path crates/kazzu-engine/Cargo.toml -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --locked --release --workspace
```

End-to-end playback tests use a local HTTP test server, synthetic test audio,
and a null audio sink. They cover streaming ranges, disconnects,
expired URLs, seeking, gapless transitions, cache behavior, and network stalls.
Provider live tests are opt-in and ignored by default; they must never gate a
pull request because remote services are unstable and may require user
credentials. This reduces regressions but cannot promise that external
providers or every output device will never fail.
