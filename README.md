# Notes Ubuntu

Checklist minimalista que fica na barra superior do Ubuntu: um clique no ícone
abre a sua lista de tarefas, outro clique a esconde.

[![CI](https://github.com/ronaldosnb/notes_ubuntu/actions/workflows/ci.yml/badge.svg)](https://github.com/ronaldosnb/notes_ubuntu/actions/workflows/ci.yml)
[![Última versão](https://img.shields.io/github/v/release/ronaldosnb/notes_ubuntu?label=vers%C3%A3o)](https://github.com/ronaldosnb/notes_ubuntu/releases/latest)
[![Licença: MIT](https://img.shields.io/github/license/ronaldosnb/notes_ubuntu?label=licen%C3%A7a)](LICENSE)

<p align="center">
  <img src="docs/screenshots/lista.png" alt="Lista de atividades com prioridades e a seção Concluídas" width="380">
  &nbsp;
  <img src="docs/screenshots/detalhes.png" alt="Diálogo de detalhes com prioridade, prazo, categoria e descrição com imagem" width="380">
</p>

Feito para o **Ubuntu 26.04** (GNOME Shell 50, Wayland), em Rust com GTK4 +
libadwaita e uma pequena extensão do GNOME Shell para o ícone da barra.

## Recursos

- **Na barra superior**: um clique no ícone (ou **Super+Alt+N**) mostra/oculta
  uma janela compacta; **Esc** ou um clique fora a escondem. Inicia junto com
  a sessão.
- **Tarefas rápidas**: digite e tecle Enter. Ao marcar, a tarefa vai para
  **Concluídas**; desmarque para devolvê-la. **Limpar** apaga as concluídas
  (com "Desfazer").
- **Reordenar** arrastando ou com **Alt+↑ / Alt+↓**.
- **Textos longos** ficam recolhidos em uma linha e se expandem ao passar o
  mouse.
- **Prioridade** (Baixa, Média, Alta), indicada por um ponto colorido.
- **Detalhes da tarefa** (clique na tarefa): prioridade, prazo com calendário,
  uma categoria reutilizável, descrição com imagens (colar com Ctrl+V,
  arrastar arquivos ou "Adicionar imagem"), datas de criação e conclusão, e
  excluir com "Desfazer".
- **Dados locais** em JSON legível, sem conta nem nuvem.

## Instalação

### Pacote .deb (recomendado)

1. Baixe o `notes-ubuntu_<versão>_amd64.deb` mais recente em
   [Releases](https://github.com/ronaldosnb/notes_ubuntu/releases/latest).
2. Instale:

   ```sh
   sudo apt install ./notes-ubuntu_<versão>_amd64.deb
   ```

3. **Na primeira instalação, saia da sessão e entre de novo** (logout/login):
   no Wayland o GNOME Shell só carrega extensões novas no login.

Na primeira execução o app ativa a extensão do ícone e cria o atalho
**Super+Alt+N** para o seu usuário. Para refazer essa configuração (por
exemplo, se você desativou a extensão ou apagou o atalho):

```sh
notes-ubuntu --setup
```

O pacote também adiciona o repositório APT do projeto, então as próximas
versões chegam com a atualização normal do sistema:

```sh
sudo apt update && sudo apt upgrade
```

<details>
<summary>Prefere adicionar o repositório APT antes de instalar?</summary>

```sh
sudo install -d -m 0755 /etc/apt/keyrings
sudo wget -qO /etc/apt/keyrings/notes-ubuntu-archive-keyring.gpg \
  https://ronaldosnb.github.io/notes_ubuntu/notes-ubuntu-archive-keyring.gpg

sudo tee /etc/apt/sources.list.d/notes-ubuntu.sources > /dev/null <<'EOF'
Types: deb
URIs: https://ronaldosnb.github.io/notes_ubuntu/
Suites: stable
Components: main
Architectures: amd64
Signed-By: /etc/apt/keyrings/notes-ubuntu-archive-keyring.gpg
EOF

sudo apt update && sudo apt install notes-ubuntu
```

Esses são exatamente os mesmos arquivos que o pacote instala, então não há
conflito se depois você instalar um `.deb` baixado das Releases.

Depois, faça logout/login uma vez, como acima.

</details>

## Uso

| Ação | Como |
| --- | --- |
| Mostrar/ocultar a janela | Clique no ícone da barra superior ou **Super+Alt+N** |
| Esconder a janela | **Esc** ou clique fora dela |
| Encerrar o app | Botão **X** no topo da janela (o ícone ou o atalho abrem de novo) |
| Adicionar tarefa | Digite no campo "Adicionar atividade…" e tecle **Enter** |
| Concluir / reabrir | Marque / desmarque a caixa da tarefa |
| Reordenar | Arraste a tarefa, ou **Alt+↑ / Alt+↓** com ela focada |
| Abrir os detalhes | Clique na tarefa (ou **Enter** com ela focada) |
| Renomear (nos detalhes) | Clique duplo no título ou **F2** |
| Imagem na descrição | **Ctrl+V**, arrastar um arquivo ou "Adicionar imagem" |
| Excluir | Lixeira na lista ou "Excluir atividade" nos detalhes (com "Desfazer") |

Linha de comando:

```sh
notes-ubuntu               # inicia o app (se preciso) e mostra/oculta a janela
notes-ubuntu --toggle      # mostra/oculta a janela
notes-ubuntu --background  # inicia sem mostrar a janela (usado no login)
notes-ubuntu --quit        # encerra o app
notes-ubuntu --setup       # ativa a extensão e o atalho para o seu usuário
notes-ubuntu --cleanup     # desfaz o --setup (antes de desinstalar)
```

O atalho pode ser trocado em *Configurações → Teclado → Atalhos de teclado →
Atalhos personalizados*, ou registrado com outra combinação:
`NOTES_UBUNTU_SHORTCUT='<Super>F9' notes-ubuntu --setup`.

## Onde ficam os dados

| O quê | Onde |
| --- | --- |
| Tarefas | `~/.local/share/notes-ubuntu/tasks.json` |
| Imagens das descrições | `~/.local/share/notes-ubuntu/images/` |
| Tamanho da janela | `~/.config/notes-ubuntu/window.json` |

A gravação é atômica. Um `tasks.json` ilegível nunca é sobrescrito: ele é
renomeado para `tasks.json.corrupt-<data>` e o app começa com a lista vazia.
Para fazer backup, copie a pasta `~/.local/share/notes-ubuntu/`.

## Desinstalar

```sh
notes-ubuntu --cleanup        # remove o atalho e a ativação da extensão do seu usuário
sudo apt remove notes-ubuntu
```

O `apt remove` mantém o repositório APT configurado
(`/etc/apt/sources.list.d/notes-ubuntu.sources` e
`/etc/apt/keyrings/notes-ubuntu-archive-keyring.gpg`), o que facilita
reinstalar; para apagá-lo também, use `sudo apt purge notes-ubuntu`.

As suas tarefas **não** são apagadas. Para apagá-las também:
`rm -r ~/.local/share/notes-ubuntu ~/.config/notes-ubuntu`.

## Desenvolvimento

Requisitos (Ubuntu 26.04):

```sh
sudo apt install rustc cargo pkg-config libgtk-4-dev libadwaita-1-dev
```

```sh
cargo run      # roda o app a partir do código
cargo test     # testes
```

Para testar sem tocar nos seus dados reais, aponte o app para arquivos
temporários. Encerre antes a instância instalada (`notes-ubuntu --quit`): o
app é de instância única, e uma segunda execução só alterna a janela da
primeira.

```sh
mkdir -p /tmp/notes-teste
echo '{"version":1}' > /tmp/notes-teste/setup.json
NOTES_UBUNTU_DATA=/tmp/notes-teste/tasks.json \
NOTES_UBUNTU_CONFIG=/tmp/notes-teste/window.json \
NOTES_UBUNTU_SETUP=/tmp/notes-teste/setup.json \
cargo run
```

| Variável | Substitui |
| --- | --- |
| `NOTES_UBUNTU_DATA` | `tasks.json` (as imagens ficam em `images/`, ao lado dele) |
| `NOTES_UBUNTU_CONFIG` | `window.json`, o tamanho da janela |
| `NOTES_UBUNTU_SETUP` | o marcador da configuração inicial; com um marcador já gravado, como acima, o app não mexe na extensão nem nos atalhos do GNOME |
| `NOTES_UBUNTU_SHORTCUT` | o atalho registrado pelo `--setup` (padrão `<Super><Alt>n`) |

Em testes automatizados, acrescente `GSETTINGS_BACKEND=memory`; detalhes no
[`CONTRIBUTING.md`](CONTRIBUTING.md#testar-sem-mexer-nos-seus-dados).

Outros scripts:

- `scripts/install.sh` — instalação de desenvolvimento só para o seu usuário,
  em `~/.local` (binário, ícones, lançador, extensão e atalho);
  `scripts/uninstall.sh` desfaz. **Não misture com o pacote .deb**: a extensão
  instalada em `~/.local` tem o mesmo UUID e se sobrepõe à do pacote. Remova
  uma instalação antes de usar a outra.
- `scripts/build-deb.sh --no-keyring` — gera um pacote `.deb` local para
  testes (requer `cargo install cargo-deb --locked` e `sudo apt install dpkg-dev`;
  veja `scripts/build-deb.sh --help`).

O código da extensão fica em
[`gnome-extension/notes-ubuntu@ronaldosnb.github.io/`](gnome-extension/notes-ubuntu@ronaldosnb.github.io/).
Para ver os erros dela: `journalctl -f -o cat /usr/bin/gnome-shell`.

### Lançando uma versão

1. Atualize a versão em `Cargo.toml`, mova as notas de `[Não lançado]` para
   uma nova seção no [`CHANGELOG.md`](CHANGELOG.md) e acrescente a entrada
   `<versão>-1` no topo de `packaging/debian/changelog`.
2. Faça o commit e envie uma tag `vX.Y.Z` (`git tag v0.2.0 && git push origin v0.2.0`).
3. O GitHub Actions compila o `.deb`, publica a Release e atualiza o
   repositório APT.

## Como funciona

- **App de instância única.** `notes-ubuntu` é uma `GApplication`
  (`io.github.ronaldosnb.NotesUbuntu`). A primeira execução fica residente com
  a janela oculta; as seguintes só repassam o comando (`--toggle`, `--quit`…)
  para ela pelo D-Bus e saem. A janela é criada uma vez e apenas
  mostrada/ocultada, então abre instantaneamente.
- **Ícone na barra.** O GNOME não exibe ícones de bandeja por padrão, então
  uma extensão mínima em GJS adiciona o botão ao painel. No clique, ela
  executa `notes-ubuntu` com um token de ativação, para que a janela receba o
  foco no Wayland. O atalho Super+Alt+N é um atalho personalizado do GNOME que
  roda `notes-ubuntu --toggle`.
- **Armazenamento.** JSON versionado (formato 2), gravado de forma atômica a
  cada alteração. Cada imagem da descrição vira uma linha `![imagem](<nome>)`
  e o arquivo fica em `images/`, com nome derivado do conteúdo. Imagens sem
  uso são apagadas na inicialização.

Mapa do código (`src/`):

| Módulo | Responsabilidade |
| --- | --- |
| `main.rs` | Linha de comando, `GApplication` e ciclo de vida |
| `window.rs` | Janela da lista: adicionar, marcar, arrastar, limpar, "Desfazer" |
| `detail.rs` | Diálogo de detalhes (prioridade, prazo, categoria, descrição) |
| `desc_editor.rs` | Editor da descrição com imagens embutidas |
| `model.rs` | Modelo das tarefas e regras (sem GTK, com testes) |
| `storage.rs` | Leitura e gravação do JSON e do tamanho da janela |
| `images.rs` | Formato da descrição e armazenamento das imagens |
| `expand.rs` | Quando um texto longo aparece inteiro ou recolhido |
| `focus_guard.rs` | Decide quando a perda de foco deve esconder a janela |
| `style.css` | Estilos da interface |

## Contribuindo

Relatos de bugs, ideias e pull requests são bem-vindos. Veja o
[`CONTRIBUTING.md`](CONTRIBUTING.md) e o [`CHANGELOG.md`](CHANGELOG.md).

## Licença

[MIT](LICENSE) © 2026 ronaldosnb

---

## English summary

**Notes Ubuntu** is a minimalist to-do checklist for the Ubuntu 26.04 top bar
(GNOME 50, Wayland). Click the panel icon or press **Super+Alt+N** to show or
hide a compact window; **Esc** or clicking outside hides it. Tasks support
drag-and-drop reordering, a "done" section with undo, priorities, due dates,
categories and descriptions with pasted images. Data stays local in
`~/.local/share/notes-ubuntu/tasks.json`.

Install the latest `.deb` from
[Releases](https://github.com/ronaldosnb/notes_ubuntu/releases/latest) with
`sudo apt install ./notes-ubuntu_<version>_amd64.deb`, then log out and back
in once. The package adds an APT repository, so updates arrive through
`sudo apt upgrade`. To uninstall: `notes-ubuntu --cleanup`, then
`sudo apt remove notes-ubuntu`.

Built with Rust, GTK4 and libadwaita, plus a tiny GNOME Shell extension. The
UI is in Brazilian Portuguese; issues and pull requests in English are welcome
too.
