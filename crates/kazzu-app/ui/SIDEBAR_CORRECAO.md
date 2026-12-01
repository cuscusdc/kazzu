# Kazzu — correção da sidebar desktop

## Aplicação

1. Copie `sidebar.slint` para `crates/kazzu-app/ui/sidebar.slint`.
2. Aplique os dois trechos de `uso.slint` ao `AppWindow` em `crates/kazzu-app/ui/app.slint` (substitua os blocos antigos, não duplique).
3. Preserve `Theme`, `Session`, `Catalog`, o layout principal, a animação de largura e a camada de granulado existente.
4. Compile o projeto e teste a versão desktop.

## Correções

- A área das playlists recebe altura explícita: altura da sidebar menos cabeçalho e margem inferior. Não depende da altura preferida do conteúdo.
- O `Flickable` usa altura de conteúdo calculada pelo número real de itens de `Catalog.playlists` e `Catalog.all-playlists`. Cada linha recebe dimensões e posição próprias. Cabeçalho e navegação ficam fora da rolagem.
- Ambas as seções são exibidas; a roda do mouse e o touchpad permitem chegar ao final. Não existe rolagem horizontal.
- A geometria do cabeçalho é compartilhada entre os estados. A superfície expandida reutiliza a cor, a transparência, o blur, o raio e a borda da moldura colapsada. A camada de grão permanece no AppWindow, como no projeto original.
- Os controles da trilha colapsada foram preservados, inclusive o rodapé vazio. A moldura externa foi separada para não depender da largura da trilha.
- As margens são aplicadas uma vez no AppWindow. Foi removida a referência interna a `right` que não estava declarada no componente extraído.
- Os botões Criar/Pesquisar/Ordenar tinham callbacks vazios no arquivo original. Nesta versão são opcionais e ficam ocultos até o AppWindow ligar os callbacks reais.

## Validação necessária no repositório

A correção foi revisada estaticamente; não foi compilada ou renderizada neste ambiente. Não foram enviados `theme.slint`, `components.slint`, `state.slint`, `catalog.slint`, os SVGs, o `app.slint` completo, nem o workspace Cargo. A implementação de `EntryRow`, a composição do grão e a orientação do ícone chevron dependem desses arquivos. Se `EntryRow` tiver uma altura interna fixa incompatível com 52px, ajuste `row-height` à medida real do componente. Os callbacks de playlists continuam usando `Session.open-playlist(p.title)` conforme o original.

Teste: expandir/recolher várias vezes; janela pequena e grande; rolar até a última playlist; abrir itens nas duas seções; ocultar Explorar; trocar tema; conferir que a sidebar colapsada e a área principal mantêm a aparência e o comportamento originais.
