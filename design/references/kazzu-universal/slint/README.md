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

A prévia usa estado demonstrativo em memória. O backend de produção do Kazzu ainda precisa ser ligado aos controles e ao catálogo desta janela. O Replay personalizado usa um recorte demonstrativo de 90 dias. O vidro usa superfícies translúcidas e sombras nativas do Slint.

## APK de demonstração

Na raiz do repositório, execute `./scripts/build-universal-demo-apk.sh` com o
SDK e o NDK do Android instalados e a toolchain Rust `aarch64-linux-android`.
Um argumento opcional define a pasta de saída. O APK é assinado com uma chave
local de teste e usa o pacote `app.kazzu.universal.demo`, separado do Kazzu.
Requer Android 8.0 ou posterior e um aparelho ARM64.
