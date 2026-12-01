# Qobuz no Kazzu

## Reprodução via mirror

`QobuzMirrorProvider` usa o [protocolo do cliente Qobuz do Antra](https://github.com/anandprtp/Antra/blob/main/antra/sources/qobuz_mirror.py).
Configure um endpoint HTTPS compatível e a chave fornecida para sua conta pelo serviço. O endpoint pode ser hospedado por terceiros, quando houver um serviço confiável disponível. O Kazzu não exige que você hospede um servidor próprio.
O registro só consulta o mirror depois que o usuário seleciona um resultado do YouTube Music.

```rust
let source = QobuzMirrorProvider::new(endpoint, key)?;
let sources: Vec<std::sync::Arc<dyn Provider>> = vec![std::sync::Arc::new(source)];
let registry = ProviderRegistry::with_youtube_music_and_sources(sources).await?;
```

A busca interna envia título e artista em campos separados. O registro compara a gravação
selecionada com os resultados. Ao resolver um candidato, o cliente lê o cabeçalho
FLAC e compara a duração declarada no áudio com a duração esperada. A chave
acompanha as requisições ao endpoint configurado. O cliente recusa redirecionamentos.

Para verificar uma faixa completa, configure `KAZZU_QOBUZ_MIRROR_URL` e
`KAZZU_QOBUZ_MIRROR_KEY` no seu ambiente. Execute o exemplo de catálogo com
`--verify` e o número da gravação. Ele informa a fonte que decodificou a faixa.

## Catálogo direto

`QobuzProvider` is an opt-in catalogue adapter. It exposes text search for
tracks, albums and artists, plus `track_metadata` lookup for an internal Qobuz
track ID. The UI should continue to search YouTube Music only; use this adapter
internally after a YouTube Music result has been selected, and do not expose
Qobuz identifiers as search results. The registry exposes `sources_for` for playback candidates.

The integrator must obtain the Qobuz-issued App ID and pass it to
`QobuzProvider::new(app_id)`. The adapter sends it as `X-App-Id`; it has no
built-in ID and never puts it in a URL. This is enough for the existing
catalogue path, but it is not sufficient to resolve playback. The adapter does
not accept or persist a user token or App Secret, and does not implement audio
playback.

The provider reports `streaming: false` and is not registered in a default
registry; callers explicitly construct and register it. A playback-capable
integration would also need explicit user authentication and Qobuz's current
entitlement/session data. Do not infer that a catalogue result is playable.
Qobuz album IDs are treated as opaque strings (including alphanumeric IDs and
leading zeros); track and artist IDs are numeric. When Qobuz supplies a track
version separately, the adapter includes it in the returned title so live,
remastered and studio versions are less likely to be grouped together. A track
ID lookup verifies that Qobuz returned the requested ID. Requests do not follow
redirects, preventing the custom App ID header from being forwarded.

Qobuz catalog search is limited to 50 results per entity and uses 5 second
connect and 15 second total HTTP timeouts. Qobuz can reject test or unauthorized
App IDs. HTTP 401/403 are classified as authentication errors; HTTP 400 is
classified as an App ID error only when Qobuz's response explicitly mentions
`app_id`/application ID. Other 400 responses remain request errors. HTTP 429 is
reported as rate limited.

A deterministic loopback test exercises `ProviderRegistry`, query encoding,
`X-App-Id`, the catalog response shape, internal track-ID lookup, and rejection
of invalid IDs. To run the live contract check after receiving a valid ID, use:

```sh
QOBUZ_APP_ID='<issued App ID>' cargo test --manifest-path backend/Cargo.toml --test qobuz_live -- --ignored
```

No successful authenticated live check has been performed yet. A simulated App
ID previously returned a credential error, so live validation remains pending
an App ID issued to Kazzu.

## Direct Qobuz playback

The older `track/getFileUrl` flow is described by community clients and by the
provided `Anattana-Labs/qobuz-api` reference, but that reference is a separate
server wrapper and is not proof that the upstream endpoint remains current.
Recent reports say Qobuz returns HTTP 410 for that endpoint. The reported
current player flow uses `/file/url` together with `/session/start` and yields
segmented, encrypted `qbz-1` CMAF data. The available public materials do not
provide a current official contract for its signing inputs, session lifecycle,
segment URL construction, key derivation, or per-frame decryption. Implementing
only URL resolution would therefore not produce playable audio and could
misrepresent the source quality.

Direct playback without a mirror stays disabled until those protocol details can be verified against
current Qobuz integration documentation or a legitimately provisioned client
and authorized test fixtures. The exact missing implementation contract is:

1. Qobuz-issued App ID/App Secret pair and a user token obtained through a
   supported sign-in flow, kept in the user's secure credential store.
2. Current, supported stream URL and session request/response schemas,
   including signatures and expiration behavior.
3. Authorized fixtures or reference vectors for segment addressing,
   `qbz-1` key derivation/decryption, seeking, and cancellation.
4. A verified rule mapping requested quality to Qobuz format and reporting
   actual codec, bit depth, sample rate, and channel count.

The existing `resolve` mock test asserts that this adapter advertises no
streaming capability and refuses to claim it can play a track. No live direct playback
test is possible until the contract and credentials above are available.

References: [Qobuz partner and advertiser information](https://www.qobuz.com/gb-en/page/annonceurs-partenariats), [Qobuz App Guidelines](https://static.qobuz.com/apps/api/Qobuz-AppsGuidelines-V1.0.pdf) (2014; points developers to API integration documentation on GitHub), and [Qobuz API Terms](https://static.qobuz.com/apps/api/QobuzAPI-TermsofUse.pdf) (require Qobuz-issued application ID and secret). The referenced [LMS Community API consumer](https://github.com/LMS-Community/plugin-Qobuz/blob/master/API.pm) sends `X-App-Id` and uses `catalog/search`; it is third-party implementation evidence, not current official documentation. The [Anattana-Labs qobuz-api reference](https://github.com/Anattana-Labs/qobuz-api) describes a wrapper using the legacy URL resolver. Current migration evidence: [cliamp issue #386](https://github.com/bjarneo/cliamp/issues/386), which reports HTTP 410 from `track/getFileUrl` and the observed `/file/url` + `/session/start` encrypted segmented flow. This issue is a community report, not an official Qobuz specification.

O teste remoto abaixo restringe a fonte de áudio ao mirror Qobuz e exige FLAC
audível com duração compatível até o fim. Configure a URL e a chave no ambiente.
A gravação padrão é “ILY, Ramona!!!” de MIDI Bunny. Para outra gravação,
defina `KAZZU_TEST_ARTIST` e `KAZZU_TEST_TITLE`.

```sh
cargo test --manifest-path backend/Cargo.toml --test qobuz_live decodes_selected_recording_to_eof_via_qobuz_mirror -- --ignored
```
