# Kazzu Universal em Slint

A janela usa os layouts de telefone e PC e troca de modo em 900 px. A implementação nativa está em `app.slint`. O catálogo, as preferências e os assets são gerados a partir do HTML, do conteúdo e dos tokens fornecidos. `MAPA.md` e `ESTADO-E-EVENTOS.md` no diretório pai descrevem a referência.

Com o Slint Viewer 1.19 instalado, execute a partir desta pasta.

```sh
./preview.sh mobile
./preview.sh desktop
```

Para gerar uma captura de um estado específico, passe um arquivo JSON ao Viewer e informe as dimensões desejadas.

```sh
printf '{"preview":"player"}\n' > /tmp/kazzu-preview.json
slint-viewer . --load-data /tmp/kazzu-preview.json --size 390x844 --screenshot /tmp/kazzu-player.png
```

Os estados disponíveis incluem `home`, `explore`, `library`, `together`, `replay`, `search`, `settings`, `player` e `queue`.

Execute `node generate-data.mjs` após atualizar os arquivos de referência. Para substituir as capas geométricas pelas imagens do HTML, coloque as imagens em `../capas/` com os nomes de `content.json` e execute o gerador novamente.

A prévia usa estado demonstrativo em memória. O backend de produção do Kazzu ainda precisa ser ligado aos controles e ao catálogo desta janela. O Replay personalizado usa um recorte demonstrativo de 90 dias. O vidro usa `backdrop-blur` do Slint 1.19. O app principal usa Skia por padrão no desktop e no backend Android; o desktop também inclui FemtoVG e fallback de software. A refração óptica do shader `kazzu-liquid-glass` existe apenas na antiga demo Universal com FemtoVG (ver `vendor/femtovg/KAZZU.md`), não no app principal nem no Skia. O Viewer depende dos renderizadores com que foi instalado.

## APK de demonstração

Na raiz do repositório, execute `./scripts/build-universal-demo-apk.sh` com o
SDK e o NDK do Android instalados e a toolchain Rust `aarch64-linux-android`.
Um argumento opcional define a pasta de saída. O APK é assinado com uma chave
local de teste e usa o pacote `app.kazzu.universal.demo`, separado do Kazzu.
Requer Android 8.0 ou posterior e um aparelho ARM64.


## Atualização Android da demo

A compilação do APK é feita pelo workflow `.github/workflows/universal-demo.yml`, com artifact `kazzu-universal-demo-arm64`. A chave descartável do Actions é adequada para testes; para atualizar o telefone preservando a instalação anterior, reassine o artifact com a chave local da demo. Não coloque essa chave nem a senha no Git.

O ícone adaptativo inclui uma camada monocromática para ícones temáticos. Em Android 12+ o ícone normal também usa os recursos de cor do sistema. O launcher determina a máscara e as animações.

A demo continua com reprodução simulada. Uma ponte Java publica uma MediaSession Android com título, artista, progresso e ações de pausar, continuar e trocar de faixa. Não há streaming nem áudio real nesta demo.

O toca-discos foi removido. A Biblioteca usa uma única grade de playlists. O conteúdo rola atrás do miniplayer e da navegação, com espaço final para alcançar todos os itens.
