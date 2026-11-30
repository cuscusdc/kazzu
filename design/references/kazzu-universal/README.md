# kazzu: base para o port em Slint

Fonte visual: `kazzu-universal.html` (telefone e desktop).

## Estrutura

```
kazzu-slint/
├── README.md
├── data/
│   ├── content.json      conteúdo real extraído do HTML (faixas, playlists, categorias)
│   └── css-tokens.json   tokens do tema escuro em uso
├── ui/
│   ├── theme.slint       global Theme (cores, raios, breakpoint)
│   ├── components.slint  Island (telefone), SideRail (desktop), TrackTile
│   └── app.slint         AppWindow (entrada do projeto)
└── docs/
    ├── ESTADO-E-EVENTOS.md   estado, callbacks e modelo de dados para o Rust
    └── MAPA.md               mapa de componentes e de efeitos CSS
```

## Validação feita

- `ui/app.slint` compila com `slint` 1.19 (bindings Python). Único aviso: edição não definida.
- O HTML de referência foi carregado e os dados foram extraídos a partir dele, sem edição manual.

Não validado: renderização. O ambiente de teste não tem display, então a janela não foi aberta.

## Como continuar

1. Criar o projeto Rust (`cargo new kazzu-app`) com as dependências `slint` (com `build.rs` usando `slint-build`) e `serde_json`.
2. Carregar `data/content.json` no Rust e preencher `quick-tiles` com `TileItem`, calculando `row` e `col`.
3. Ligar os callbacks de `AppWindow` ao estado descrito em `docs/ESTADO-E-EVENTOS.md`.
4. Portar as telas na ordem: player, explorar, biblioteca, replay, busca, configurações.
5. Abrir a janela em telefone e desktop e comparar com o HTML lado a lado.

## Decisões já tomadas

- Breakpoint de 900px entre layout de telefone e desktop.
- Cor padrão do player: capa como principal; discos como opção.
- Navegação do telefone com rótulos (Início, Explorar, Biblioteca); Together no desktop, na barra lateral.
- Ferramentas do player só com ícones; "Este aparelho" em ilha pequena embaixo.
