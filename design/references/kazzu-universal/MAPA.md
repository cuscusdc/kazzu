# Mapa de componentes: kazzu-universal.html para Slint

Substitui `kazzu-slint-mapa.md` (que tinha como base o `kazzu-responsivo.html`).

## Componentes

| Slint | No HTML | Telefone | Desktop | Status |
|---|---|---|---|---|
| `AppWindow` | `#app` | janela, `wide = width >= 900px` | idem | pronto (esqueleto) |
| `Island` | `#island` (`.mini` + `.dock`) | ilha inferior com rótulos | oculta | pronto (sem o mini player) |
| `SideRail` | `.desktop-rail` | oculta | MENU, playlists fixadas, recolher | pronto (sem playlists) |
| `MiniPlayer` | `.mini` | linha com capa, título, curtir, anterior, play, próxima | barra inferior com volume e progresso | não começou |
| `SearchBubble` | `#search-bubble` | botão redondo, canto inferior direito | oculto (busca na barra superior) | não começou |
| `TopBar` | `.app-toolbar` | marca à esquerda; Together e Replay à direita | busca larga + Replay com ícone + avatar | não começou |
| `TrackTile` | `.tile` / `.hm-tile` | capa quadrada com rótulo | idem, grade automática | pronto |
| `TileGrid` | `.grid-tiles.g33` | 3 colunas | `floor(largura / 150)` colunas | pronto (cálculo no Rust) |
| `PlayerScreen` | `#player` | capa principal, título com curtir e compartilhar, transporte, progresso, volume, ilhas de ferramentas | capa à esquerda, controles à direita | não começou |
| `PlaybackBar` | `.kz-transport`, `.kz-bottom` | play grande no centro | idem | não começou |
| `ToolIsland` | `.kz-tools` (quatro opções) | ilha em cima, só ícones | idem | não começou |
| `DeviceChip` | `#p-device` | ilha pequena embaixo | idem | não começou |
| `Turntable` | `.p-disc`, `.p-arm` | só no modo "disco" | idem | não começou |
| `ExploreScreen` | `renderExplore` | sugestões, "Sua próxima descoberta" | idem | não começou |
| `LibraryScreen` | `renderLibrary` | filtros, playlists, artistas | idem | não começou |
| `ReplayScreen` | `renderReplay` | cartões, ranking, período | idem | não começou |
| `SearchScreen` | `renderSearch` | resultados | idem | não começou |
| `SettingsScreen` | `renderSettings` | categorias e linhas | idem | não começou |

## Efeitos de CSS sem equivalente direto

| Efeito | Substituição |
|---|---|
| `backdrop-filter` (vidro) | `Theme.glass`, cor semitransparente |
| Contorno de luz em gradiente cônico | borda sólida de 1 px |
| `color-mix(...)` | variantes calculadas no Rust |
| Squircle (`corner-shape`) | `border-radius` |
| `cqw`, `cqh`, `dvh` | `width`/`height` com bindings |
| `env(safe-area-inset-*)` | `Theme.safe-top`, `Theme.safe-bottom` |
| `@keyframes` e `--spring` | `animate` |
| Blobs animados de fundo | imagem estática ou removido |

## Ordem de port

1. `Theme`, `TopBar`, `Island`, `SideRail`.
2. `TrackTile` e `TileGrid`; tela de início completa.
3. `PlayerScreen`: capa, título, transporte, progresso, `ToolIsland` e `DeviceChip`.
4. `ExploreScreen`, `LibraryScreen`.
5. `ReplayScreen`, `SearchScreen`, `SettingsScreen`.

Depois de cada etapa, comparar com o HTML nas duas larguras (390 px e 1366 px).
