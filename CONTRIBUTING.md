# Contribuindo

Obrigado pelo interesse! Bugs, ideias e pull requests são bem-vindos. Para
mudanças maiores, abra uma issue antes para combinarmos a abordagem.

## Ambiente

Ubuntu 26.04 (GNOME 50, Wayland) com:

```sh
sudo apt install rustc cargo pkg-config libgtk-4-dev libadwaita-1-dev
```

```sh
cargo run                    # roda o app
cargo test                   # testes
cargo fmt                    # formatação
cargo clippy --all-targets   # lint
```

## Testar sem mexer nos seus dados

O app é de instância única: se o Notes Ubuntu instalado estiver rodando,
`cargo run` só alterna a janela dele. Encerre-o antes com
`notes-ubuntu --quit` e aponte o app para arquivos temporários:

```sh
mkdir -p /tmp/notes-teste
echo '{"version":1}' > /tmp/notes-teste/setup.json
NOTES_UBUNTU_DATA=/tmp/notes-teste/tasks.json \
NOTES_UBUNTU_CONFIG=/tmp/notes-teste/window.json \
NOTES_UBUNTU_SETUP=/tmp/notes-teste/setup.json \
cargo run
```

- `NOTES_UBUNTU_DATA`: arquivo de tarefas (as imagens ficam em `images/`, ao
  lado dele).
- `NOTES_UBUNTU_CONFIG`: arquivo com o tamanho da janela.
- `NOTES_UBUNTU_SETUP`: marcador da configuração inicial. Sem ele, a primeira
  execução ativa a extensão e registra o atalho nas suas configurações reais
  do GNOME; com um marcador já gravado (como acima), nada disso acontece.

Atenção: `dbus-run-session` não isola as configurações do GNOME (o dconf
grava em `~/.config/dconf`). Em testes automatizados ou sem tela (`xvfb-run`),
use o marcador **e** `GSETTINGS_BACKEND=memory`, para que nada chegue às suas
configurações reais. Para testar o `--setup` / `--cleanup` de verdade, rode-os
na sua sessão sabendo que eles alteram o atalho e a lista de extensões ativas
(`--cleanup` desfaz o `--setup` e mantém as tarefas).

Para testar a extensão do GNOME Shell, use `scripts/install.sh` (instala em
`~/.local`) e faça logout/login; os erros dela aparecem em
`journalctl -f -o cat /usr/bin/gnome-shell`. Não use essa instalação junto com
o pacote `.deb`: remova uma antes de usar a outra.

## Commits

Mensagens em português, no imperativo, curtas e descrevendo o que muda, como
no histórico:

```
Adiciona modal de detalhes da atividade
Corrige fechamento ao redimensionar
```

Um commit por mudança lógica.

## Pull requests

Antes de abrir o PR, confira:

- [ ] `cargo test` passa (rode também `cargo fmt` e `cargo clippy --all-targets` se tiver instalados)
- [ ] testei a mudança no app (no Wayland, se mexe em foco, janela ou extensão)
- [ ] textos da interface em português, no mesmo tom do restante
- [ ] `README.md` atualizado, se o uso mudou
- [ ] entrada em `[Não lançado]` no `CHANGELOG.md`, se o usuário percebe a mudança
