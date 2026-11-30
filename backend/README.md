# Kazzu backend

Biblioteca Rust para busca e reprodução de áudio no dispositivo. O pacote em
`backend/` tem seu próprio workspace e lockfile. Ele pode ser usado por
chamadas Rust no mesmo processo, sem servidor, sem interface gráfica e sem
dependência do backend antigo do Kazzu.

## Experimentar a reprodução

Em uma máquina com saída de áudio, execute a partir da raiz do repositório:

```sh
cargo run --manifest-path backend/Cargo.toml --release --example internet_archive_player -- --public-streams "独立音乐"
```

O exemplo pesquisa NetEase e Internet Archive. Escolha a faixa **独立音乐** da
NetEase quando estiver disponível na sua região. A busca também pode retornar
faixas para as quais o provedor não concede áudio. O exemplo indica a falha e
permite escolher outra faixa. Sem `--public-streams`, consulta apenas o
Internet Archive. No Linux, a compilação requer bibliotecas de desenvolvimento ALSA.

Para tocar um áudio público do Bilibili, use seu ID numérico:

```sh
cargo run --manifest-path backend/Cargo.toml --release --example internet_archive_player -- --bilibili 777180
```

## Provedores

| Provedor | Disponível na biblioteca | Verificação e limite |
| --- | --- | --- |
| NetEase Cloud Music | Busca de faixas, álbuns e artistas, metadados, capas, letras LRC e streaming anônimo de faixas que o serviço entrega como gratuitas. | Experimental. Uma faixa real de 128 s foi decodificada integralmente e reproduzida até o fim em saída ALSA virtual. O acesso varia por faixa e possivelmente por região. O teste confirmado é MP3. |
| Internet Archive | Busca, metadados e streaming progressivo de arquivos originais com licença aberta declarada pelo uploader. | O serviço não confirma a declaração de licença do uploader. |
| Deezer | Busca de faixas, álbuns e artistas, com capas. | Catálogo real verificado. A API pública avaliada não entrega faixas completas. |
| QQ Music | Busca anônima de faixas. | Catálogo real verificado. O serviço recusou a resolução de áudio anônima nas faixas consultadas. |
| Bilibili | Metadados por ID de áudio e resolução experimental de URLs de faixas completas. | Metadados e decodificação integral de uma faixa de 230 s verificados com o serviço real. A rota continua experimental e aceita apenas busca por ID. |
| TIDAL | Desabilitado. | A [API oficial](https://developer.tidal.com/reference) exige credenciais da integração. Os [termos do desenvolvedor](https://developer.tidal.com/documentation/guidelines/guidelines-developer-terms-3_0) indicam reprodução pelo Player oficial. |
| Qobuz | Desabilitado. | A [API Qobuz](https://static.qobuz.com/apps/api/QobuzAPI-TermsofUse.pdf) exige chave de aplicação emitida pelo provedor. |
| Amazon Music | Desabilitado. | A [API Amazon Music](https://developer.amazon.com/docs/music/landing_home) está em beta fechado. |
| Apple Music | Desabilitado. | Reprodução pela integração oficial [MusicKit](https://developer.apple.com/musickit/), com autorização do usuário e SDK da plataforma. |
| KuGou | Desabilitado. | A rota de busca examinada respondeu sem resultados. A referência de reprodução usa uma rota HTTP antiga. |
| Kuwo, Migu e JOOX | Desabilitados. | Sem rota de reprodução completa validada neste trabalho. |

`ProviderRegistry::with_public_streams()` registra NetEase e Internet Archive.
`ProviderRegistry::with_public_catalogs()` registra Deezer, QQ Music e Internet
Archive. Para usar Bilibili, instancie `BilibiliProvider` e chame `audio_metadata`
com o ID de uma página de áudio (`/audio/au<ID>`). É possível registrar os
adaptadores individualmente com `ProviderRegistry::register`.

Referências de protocolo usadas nesta implementação: [Music-Api](https://github.com/MoTeam-cn/Music-Api)
(Apache-2.0) para NetEase e QQ Music, e [bpi-rs](https://github.com/Yuelioi/bpi-rs/blob/main/src/audio/client.rs)
e [documentação da resposta de áudio](https://github.com/Janson20/bilibili-api-collect-mirror/blob/master/docs/audio/musicstream_url.md)
para Bilibili. Para NetEase, a rota de busca usada é `/api/search/get`: a variante
`/web` examinada retornou uma resposta incompatível. Nenhum desses projetos é
dependência de execução.

## Motor

- Busca paralela limitada, timeouts por provedor e resultados parciais quando um
  provedor falha. Cache opcional em memória com limite de entradas e validade.
- Agrupamento de gravações equivalentes com base em ISRC ou metadados completos.
  `resolve_with_fallback` tenta resolver fontes. `open_with_fallback` também
  testa a chegada dos primeiros bytes antes de selecionar a fonte. A seleção
  segue a ordem do chamador e não troca de fonte no meio da reprodução.
- O fluxo HTTP entrega os bytes de forma incremental. O player usa um
  buffer de 32.768 amostras e faz leituras e decodificação fora do callback de
  áudio. Avançar ou voltar usa HTTP Range quando o servidor oferece suporte.
  A posição se refere às amostras da faixa, mesmo durante pausas para buffering.
- Decodifica FLAC, MP3, AAC/MP4, ALAC, Vorbis/Ogg, WAV/PCM, AIFF e ADPCM. A
  qualidade anunciada pelo provedor fica separada do áudio decodificado. O player
  envia PCM em `f32` para o sistema, que determina a saída final.
- Faltam Opus, modo bit-perfect, fila contínua, prefetch de faixa,
  fallback durante a reprodução e integração com a interface do Kazzu.

## Verificação

```sh
cargo fmt --manifest-path backend/Cargo.toml -- --check
cargo check --manifest-path backend/Cargo.toml --all-targets --locked
cargo clippy --manifest-path backend/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path backend/Cargo.toml --locked
cargo build --manifest-path backend/Cargo.toml --release --locked
```

Os testes remotos ficam fora da suíte padrão porque dependem da rede. Para
verificar até o fim uma fonte real NetEase, com contagem de amostras e duração:

```sh
cargo test --manifest-path backend/Cargo.toml --locked --test netease_live -- --ignored --nocapture
```

O benchmark usa um WAV sintético estéreo de 30 s a 48 kHz servido por HTTP
local. Mede a abertura do fluxo, chegada da primeira amostra e vazão de
decodificação. Em Linux, use `/usr/bin/time -v` no executável produzido por
`cargo bench --no-run` para medir CPU e pico de RAM do processo. Inclui o
servidor de teste e a geração do WAV na medição de processo.

```sh
cargo bench --manifest-path backend/Cargo.toml --locked --bench stream_decode
```

Uma medição local em release: cerca de 0,63 ms até a primeira amostra, 12,7 ms
para decodificar 2.880.000 amostras, 31 ms de CPU e 12,2 MiB de pico de RAM.
Esses números descrevem o cenário local com WAV, sem medir rede externa,
FLAC ou saída física.
