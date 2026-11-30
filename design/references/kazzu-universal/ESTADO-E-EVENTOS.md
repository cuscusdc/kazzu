# kazzu para Slint: estado, eventos e dados

Fonte: `kazzu-universal.html`. Este documento descreve o que o Rust precisa expor à UI em Slint.

## 1. Onde está cada coisa

| Arquivo | Conteúdo |
|---|---|
| `data/content.json` | `tracks` (27 faixas), `suggested` (8 playlists sugeridas), `library` (stats, playlists, artistas), `categories` (10 categorias). Extraído do HTML. |
| `data/css-tokens.json` | Tokens do tema escuro em uso (cores e medidas) |
| `ui/theme.slint` | Global `Theme` com os tokens |
| `ui/components.slint` | `Island`, `SideRail`, `TrackTile` |
| `ui/app.slint` | `AppWindow` com breakpoint, grade de atalhos e eventos |

## 2. Modelo de dados (Rust)

Campos de uma faixa em `content.json` (`tracks[i]`):

```rust
struct Track {
    id: String,        // usado em play_track
    title: String,
    artist: String,
    album: String,
    duration: u32,     // segundos
    pos: u32,          // posição salva
    tint: String,      // cor de fundo da capa, "#rrggbb"
    art: String,       // motivo da capa (ver motif)
    motif: String,
    lyrics: Vec<String>,
    image: Option<String>,
}
```

Playlists e categorias seguem a mesma linha: ler de `content.json` com `serde_json` e converter para `VecModel` de `TileItem` (definida em `app.slint`).

Campos de `TileItem`: `title`, `tint`, `row`, `col`. `row` e `col` são calculados no Rust: `col = i % cols`, `row = i / cols`, com `cols = 3` no telefone e `cols = floor(largura / 150)` no desktop.

## 3. Estado da aplicação

Variáveis do JavaScript (`STATE`, linha ~3148) e onde viram estado no Rust:

| Estado JS | Rust (sugestão) | Observação |
|---|---|---|
| `STATE.screen` | `screen: i32` (0 início, 1 explorar, 2 biblioteca, 3 together, 4 replay, 5 busca, 6 configurações) | exposto como `in property <int> screen` |
| `STATE.history` | `Vec<i32>` | pilha do botão voltar |
| `STATE.player.index` | `current: usize` | índice em `tracks` |
| `STATE.player.pos` | `position: f32` | segundos; atualizar por timer (`startTick`/`stopTick` no JS) |
| `STATE.player.playing` | `playing: bool` | |
| `STATE.player.shuffle` / `repeat` | `shuffle: bool`, `repeat: bool` | |
| `STATE.player.likedTracks` | `liked: HashSet<String>` | |
| `STATE.player.lyricsOpen` | `lyrics_open: bool` | |
| `STATE.player.volume` | `volume: f32` (0 a 100) | |
| `STATE.queueOpen` | `queue_open: bool` | |
| `STATE.replayTab` | `replay_period: i32` | |
| `RP` (período, intervalo, história) | `replay: ReplayState` | |
| `HM.filter` | `home_filter: i32` | filtros Tudo, Playlists, Músicas, Álbuns, Artistas |
| `PREFS` (colunas, raio, modo amoled, navegação) | `prefs: Prefs` | colunas da grade vêm daqui |
| `STATE.glass`, `schemeSeed` | `theme_seed: Option<Color>` | cores dinâmicas vindas da capa |

## 4. Eventos (UI para Rust)

Callbacks que a UI deve disparar. Os nomes JS entre parênteses são as funções atuais.

| Callback Slint | Função JS | Ação no Rust |
|---|---|---|
| `navigate(int)` | `navigate`, `navigateFromToolbar` | troca `screen`, empilha em `history` |
| `back()` | `back` | desempilha `history` |
| `play-track(int)` | `playTrack` | define `current`, zera `position`, `playing = true` |
| `play-random()` | `playRandom` | sorteia faixa |
| `toggle-play()` | `togglePlay` | alterna `playing` |
| `next()` / `prev()` | `next`, `prev` | muda `current` |
| `seek(float)` | `seek` | ajusta `position` |
| `set-volume(float)` | `setVolume` | ajusta `volume` |
| `toggle-mode(string)` | `toggleMode` | `shuffle` ou `repeat` |
| `toggle-like()` | `toggleLike` | altera `liked` |
| `open-player()` / `close-player()` | `openPlayer`, `closePlayer` | mostra ou esconde o player |
| `open-queue()` / `close-queue()` | `openQueue`, `closeQueue` | |
| `toggle-lyrics()` | `toggleLyrics` | |
| `set-vinyl-mode(string)` | `setVinylMode` | `cover`, `both` ou `disc` (padrão `cover`) |
| `search(string)` | `searchFromToolbar`, `updateSearchResults` | filtra catálogo |
| `set-replay-period(int)` | `rpSetPeriod` | |
| `share()` | `share` | ação do sistema |

## 5. Regras de layout que o Rust não deve duplicar

- Breakpoint: `wide = width >= 900px`. Telefone usa `Island`; desktop usa `SideRail`.
- Player do telefone: capa principal, modo `cover` por padrão, discos como opção.
- Barra de ferramentas do player: duas ilhas (opções em cima, "Este aparelho" embaixo). Só ícones.
- Topo do telefone: marca à esquerda; Together e Replay à direita, só ícones.
- Grade de início: 3 colunas e 8 faixas + "Aleatório" no telefone; 10 faixas no desktop.

## 6. Mapa de telas

| Tela | Estado no `ui/` | Próximo passo |
|---|---|---|
| Início (home) | esqueleto com grade de atalhos | adicionar playlists, álbuns, artistas |
| Barra lateral / ilha | pronto (`SideRail`, `Island`) | ligar aos callbacks |
| Player | não começou | `PlayerScreen` com capa, transporte, progresso, ferramentas |
| Explorar | não começou | sugestões, álbuns, toca-discos |
| Biblioteca | não começou | filtros, playlists, artistas |
| Replay | não começou | cartões, ranking, período, história |
| Busca | não começou | resultados por categoria |
| Configurações | não começou | preferências (`PREFS`) |

## 7. Efeitos do CSS sem equivalente direto (resumo)

- `backdrop-filter` (vidro): usar cor semitransparente em `Theme.glass`.
- Gradiente cônico do contorno de luz: borda sólida de 1 px.
- `color-mix`: variantes calculadas no Rust e guardadas em `Theme`.
- Squircle (`corner-shape`): `border-radius` comum.
- Unidades de contêiner (`cqw`, `dvh`): `width`/`height` com bindings.
- `env(safe-area-inset-*)`: propriedades `safe-top`/`safe-bottom` no `Theme`, preenchidas pelo sistema.
- Animações (`@keyframes`, `--spring`): `animate` nas propriedades.

## 8. Limitações conhecidas

- O projeto em `ui/` compila (Slint 1.19), mas não foi renderizado: o ambiente de teste não tem display. Antes de avançar, abrir a janela num dispositivo real ou com `Xvfb`.
- Ícones: os caminhos SVG de `ICONS` devem virar `Path` do Slint ou PNGs. Não estão no projeto ainda.
- Fonte: incluir "Roboto Flex" no projeto (`import` de arquivo de fonte).
- Os dados de `content.json` são de exemplo. Substituir por fonte real antes de publicar.
