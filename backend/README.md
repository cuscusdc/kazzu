# Kazzu backend

Biblioteca Rust para busca e reprodução local. O pacote em `backend/` tem
workspace e lockfile próprios, não depende do frontend e não inicia servidor
local para o app.

## Busca e reprodução

A busca de catálogo que o app apresenta é exclusivamente do YouTube Music:
`ProviderRegistry::search()` consulta somente esse adaptador e seus resultados
são os únicos que devem aparecer na tela. A busca recebe texto do usuário; IDs
internos permanecem dentro do backend.

Depois que uma faixa é selecionada, `ProviderRegistry::sources_for(&track)`
consulta as fontes configuradas usando artista e título, confirma equivalência
com metadados e retorna candidatos internos de reprodução. Algumas fontes fazem
um mapeamento direto pelo ID interno da faixa do YouTube Music. O método
`resolve_with_fallback()` tenta os candidatos nessa ordem e só aceita a mesma
gravação. TIDAL vem primeiro quando configurado; fontes públicas vêm depois; o
ripper Muzo Data fica por último.

Exemplo de integração com busca do YouTube Music e Muzo Data como último
fallback (o builder também registra Internet Archive e NetEase como fontes):

```rust
use std::sync::Arc;
use kazzu_backend::{
    AudioPlayer, AudioQuality, MuzoDataProvider, Provider, ProviderRegistry, SearchQuery,
};

let muzo: Arc<dyn Provider> = Arc::new(MuzoDataProvider::new(api_key)?);
let registry = ProviderRegistry::with_youtube_music_and_sources([muzo]).await?;
let report = registry.search(&SearchQuery::new("artista título")).await;
let selected = &report.results.tracks[0];
let matches = registry.sources_for(selected).await;
let descriptor = registry
    .resolve_with_fallback(selected, &matches.sources, AudioQuality::Lossless)
    .await?;
let player = AudioPlayer::open(&descriptor)?;
```

O app deve mostrar falhas parciais de `search()` e de `sources_for()` sem
substituir o resultado do catálogo por faixas de outros provedores. Para evitar
requisições desnecessárias, chame `sources_for()` depois da seleção da faixa.
`search_youtube_music_with_sources()` existe como conveniência para pré-carregar
fontes de todos os resultados, mas não é necessário para a tela de busca.

## Estado dos provedores

| Provedor | Papel no backend | Estado e limites conhecidos |
| --- | --- | --- |
| YouTube Music | Único catálogo visível: busca textual de faixas, álbuns, artistas e capas. | Experimental; usa `ytmapi-rs` sobre a API interna do cliente web. Não resolve áudio. |
| TIDAL | Fonte de playback e busca interna para correspondência. | Experimental; requer gateway compatível configurado pelo app. Aceita somente FLAC completo, progressivo e não criptografado. Os endpoints públicos examinados não iniciaram reprodução com sucesso; nenhum é selecionado por padrão. |
| NetEase Cloud Music | Busca interna, metadados, capas, letras LRC e fonte de playback. | Experimental; disponibilidade varia por faixa e região. Uma faixa real foi decodificada até o fim; o teste confirmado era MP3. |
| Internet Archive | Busca interna e fonte de playback progressivo. | Fonte pública incluída no builder; disponibilidade e formato variam por item. |
| Muzo Data | Fonte de playback FLAC ligada diretamente ao ID interno do YouTube Music. | Experimental, opt-in e último fallback. Requer chave API; probe real observado como 16-bit/44,1 kHz. O serviço não informa processamento anterior ao FLAC. |
| Qobuz | Catálogo interno para busca e metadados. | Requer App ID configurado. Playback permanece indisponível no estado investigado; detalhes em [QOBUZ.md](QOBUZ.md). |
| Deezer | Catálogo interno de faixas, álbuns e artistas. | Busca real verificada, sem fonte de áudio implementada. |
| QQ Music | Catálogo interno de faixas. | Busca real verificada, sem resolução de áudio validada. |
| Spotify Soloist | Controle do processo local, eventos, fila, metadados e comandos do player. | Não fornece um `StreamDescriptor`: o próprio Soloist toca o áudio fora do decoder do Kazzu e requer instalação/processo local. |
| Bilibili | Consulta de metadados e resolução de áudio por ID interno. | Reprodução progressiva de uma faixa foi decodificada até o fim; sem busca por texto para correspondência no fluxo do app. |
| Amazon Music, Apple Music, KuGou, Kuwo, Migu e JOOX | Slots reservados na interface comum. | Desabilitados até que exista integração de busca interna e reprodução verificável. |

### Fontes TIDAL

Configure um gateway `binimum/hifi-api` compatível explicitamente; ele não é
criado nem hospedado por esta biblioteca:

```rust
let registry = ProviderRegistry::with_youtube_music_and_tidal_gateway(gateway_url).await?;
```

Esse gateway participa somente da correspondência e reprodução internas. A tela
continua pesquisando exclusivamente YouTube Music. Probes recentes encontraram
instâncias públicas que respondiam à busca, mas as rotas de reprodução
retornaram erros ou indisponibilidade; portanto não há uma URL pública embutida
no app. Sem um gateway funcional ou outra fonte TIDAL configurada, esse
provedor não estará disponível para playback.

### Rippers

Muzo Data é integrado como fonte de último recurso, não como catálogo de busca.
Compara pelo ID de vídeo da faixa selecionada no YouTube Music, pede um fluxo
FLAC, valida o ID retornado, o host CDN, os primeiros 42 bytes do FLAC e o
suporte a Range antes de entregar a URL ao streaming. A chave é mantida apenas
em memória e não aparece em `Debug`. Configure `MUZO_DATA_API_KEY` no app e
registre `MuzoDataProvider`; o exemplo abaixo demonstra a busca normal do
YouTube Music seguida da resolução por fontes:

```sh
MUZO_DATA_API_KEY='<sua chave>' \
cargo run --manifest-path backend/Cargo.toml --release --example muzo_data_player -- 'artista título'
```

Antra e Lucida também foram examinados. Os fluxos verificados preparavam
arquivos para download e não demonstraram uma fonte incremental utilizável pelo
player. Não são chamados no caminho de reprodução, que precisa começar antes de
baixar a faixa completa. Se esses serviços oferecerem uma URL HTTP progressiva
com Range, podem ser adicionados depois como adaptadores independentes.

### Outros adaptadores

Qobuz só deve participar como busca interna se o integrador fornecer App ID:
`QobuzProvider::new(app_id)`. A busca do registro visível continua sendo do
YouTube Music. O método de reprodução do Qobuz retorna indisponibilidade; a
implementação antiga retornou HTTP 410 e o fluxo atual observado usa segmentos
criptografados não documentados o bastante para validar a decodificação. Veja
[QOBUZ.md](QOBUZ.md).

Deezer, QQ Music, Qobuz, NetEase, Internet Archive e TIDAL não são misturados
na resposta de catálogo mostrada ao usuário. Seus IDs só entram no estado interno
de candidatos para fontes ou metadados.

Spotify Soloist é um player local separado, não uma URL de áudio do Kazzu.
Depois que o usuário iniciar e configurar o processo Soloist, use
`SoloistConfig` e `SoloistConnection`; o WebSocket fica restrito ao loopback.
Isso oferece controle e eventos do player, mas não encaminha áudio pelo decoder
ou EQ do Kazzu.

Referências técnicas: [Music-Api](https://github.com/MoTeam-cn/Music-Api)
(Apache-2.0) para protocolos NetEase e QQ Music, [bpi-rs](https://github.com/Yuelioi/bpi-rs/blob/main/src/audio/client.rs)
e [documentação da resposta de áudio Bilibili](https://github.com/Janson20/bilibili-api-collect-mirror/blob/master/docs/audio/musicstream_url.md).
O adapter TIDAL segue o protocolo de [binimum/hifi-api](https://github.com/binimum/hifi-api).
Esses projetos são referências de protocolo, não dependências de execução.

## Motor

- Cache de metadados opcional, limitado por número de entradas e validade.
- Timeouts e concorrência limitados por provedor; falhas parciais em relatórios.
- Correspondência conservadora por ISRC ou metadados completos, incluindo título,
  artista, álbum, duração e edição da gravação.
- `open_with_fallback()` pode verificar a chegada dos primeiros bytes antes de
  selecionar uma fonte. Não troca de faixa no meio da reprodução.
- O fluxo HTTP entrega bytes incrementalmente e aceita seeking via HTTP Range
  quando a fonte oferece suporte. O player usa buffer limitado e decodifica fora
  do callback de áudio.
- Decodifica FLAC, MP3, AAC/MP4, ALAC, Vorbis/Ogg, WAV/PCM, AIFF e ADPCM. A
  qualidade anunciada pelo provedor fica separada do formato efetivamente lido.
  O player envia PCM em `f32` para o sistema, que determina a saída final.
- Ainda faltam Opus, modo bit-perfect, fila contínua, prefetch e fallback durante
  a faixa; não são declarados como implementados.

## Verificação

```sh
cargo fmt --manifest-path backend/Cargo.toml -- --check
cargo check --manifest-path backend/Cargo.toml --all-targets --locked
cargo clippy --manifest-path backend/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path backend/Cargo.toml --locked
cargo build --manifest-path backend/Cargo.toml --release --locked
```

Os testes remotos ficam ignorados por padrão. Para verificar uma faixa real do
NetEase até o fim:

```sh
cargo test --manifest-path backend/Cargo.toml --locked --test netease_live -- --ignored --nocapture
```

O teste Muzo também é opt-in; requer `MUZO_DATA_API_KEY` e
`MUZO_DATA_QUERY` e pode usar `--ignored --nocapture`. Os testes padrão usam
serviços loopback e um fixture FLAC sintético.

O benchmark gera WAV estéreo sintético de 30 s/48 kHz e mede abertura do fluxo,
primeira amostra e vazão de decodificação. Para CPU e pico de RAM, execute com
`/usr/bin/time -v` o binário produzido por `cargo bench --no-run`; essa medida
inclui servidor local de fixture e geração do WAV.

```sh
cargo bench --manifest-path backend/Cargo.toml --locked --bench stream_decode
```

Em execuções release nesta máquina, a primeira amostra chegou em 0,7–1,0 ms e
2.880.000 amostras foram decodificadas em 14,8–16,3 ms (1.844–2.032× tempo
real). Uma medição teve 29 ms de CPU de usuário e pico de RSS de 12,1 MiB. É
um cenário WAV local e não mede rede externa, FLAC ou saída física.
