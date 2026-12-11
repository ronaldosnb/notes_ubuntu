# Notes Ubuntu

Checklist de atividades que fica na barra superior do Ubuntu (GNOME). Um ícone
aparece no canto superior direito; **um clique** nele (ou o atalho
**Super+Alt+N**) abre a janela com a sua lista de tarefas, e outro clique a
fecha. O ícone não tem menu.

O ícone é fornecido por uma pequena extensão do GNOME Shell que acompanha o
projeto (`gnome-extension/notes-ubuntu@ronaldosnb.github.io`) e é instalada
junto com o app.

## Funcionalidades

- Adicionar, editar e excluir tarefas
- Reordenar tarefas arrastando
- Marcar uma tarefa a move para **Concluídas**; desmarcar a devolve à lista
- Limpar as tarefas concluídas
- Mover e redimensionar a janela à vontade, sem que ela se feche
- Mostrar/ocultar a janela pelo ícone da barra superior ou por **Super+Alt+N**
- Encerrar o app pelo botão **X** no topo da janela; para abri-lo de novo,
  basta clicar no ícone da barra superior (ou usar o atalho)

## Requisitos

- Ubuntu 26.04 (GNOME Shell 50, Wayland)
- Dependências de compilação:

  ```sh
  sudo apt install rustc cargo pkg-config libgtk-4-dev libadwaita-1-dev
  ```

## Instalação

```sh
./scripts/install.sh
```

O script compila o projeto e instala tudo apenas para o seu usuário (sem sudo):

- binário em `~/.local/bin/notes-ubuntu`
- ícone, lançador no menu de aplicativos e início automático ao fazer login
- extensão do GNOME Shell com o ícone da barra superior, em
  `~/.local/share/gnome-shell/extensions/notes-ubuntu@ronaldosnb.github.io`
  (já ativada pelo script)
- atalho global **Super+Alt+N** para mostrar/ocultar a janela (os seus outros
  atalhos personalizados são preservados)

Para usar outro atalho: `NOTES_UBUNTU_SHORTCUT='<Super>F9' ./scripts/install.sh`.
O atalho também pode ser alterado depois em *Configurações → Teclado → Atalhos
de teclado → Atalhos personalizados*.

**Na primeira instalação, saia da sessão e entre de novo (logout/login)** para o
ícone aparecer na barra superior: no Wayland o GNOME Shell só carrega extensões
novas no login. O atalho **Super+Alt+N** funciona imediatamente.

Rodar o script novamente atualiza a instalação (e reinicia o app, se estiver
aberto). Alterações na extensão também só passam a valer no próximo login.

Para instalar sem mexer nas configurações do GNOME (atalho e ativação da
extensão): `NOTES_UBUNTU_SKIP_GSETTINGS=1 ./scripts/install.sh`. Nesse caso,
ative a extensão depois com `gnome-extensions enable notes-ubuntu@ronaldosnb.github.io`
ou pelo app *Extensões*.

## Desinstalação

```sh
./scripts/uninstall.sh
```

Remove o binário, os ícones, os atalhos de menu/início automático, a extensão
do GNOME Shell (desativando-a) e o atalho de teclado. As suas tarefas **não**
são apagadas.

## Uso pela linha de comando

```sh
notes-ubuntu               # inicia o app ou mostra/oculta a janela
notes-ubuntu --toggle      # mostra/oculta a janela
notes-ubuntu --background  # inicia sem mostrar a janela
notes-ubuntu --quit        # encerra o app
```

## Onde ficam os dados

As tarefas são salvas em `~/.local/share/notes-ubuntu/tasks.json`.

## Desenvolvimento

```sh
cargo run
```

O código da extensão fica em `gnome-extension/notes-ubuntu@ronaldosnb.github.io/`.
Para ver os erros dela: `journalctl -f -o cat /usr/bin/gnome-shell`.
