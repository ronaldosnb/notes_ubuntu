# Notes Ubuntu

Checklist de atividades que fica na barra superior do Ubuntu (GNOME). Um ícone
aparece no canto superior; ao clicar nele (ou usar o atalho **Super+Alt+N**),
abre-se uma janela com a sua lista de tarefas.

## Funcionalidades

- Adicionar, editar e excluir tarefas
- Reordenar tarefas arrastando
- Marcar uma tarefa a move para **Concluídas**; desmarcar a devolve à lista
- Limpar as tarefas concluídas
- Fechar a janela com **Esc** ou clicando fora dela

## Requisitos

- Ubuntu 26.04 (GNOME, Wayland)
- Extensão **Ubuntu AppIndicators** ativada (já vem ativada por padrão no Ubuntu)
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
- ícones, lançador no menu de aplicativos e início automático ao fazer login
- atalho global **Super+Alt+N** para mostrar/ocultar a janela (os seus outros
  atalhos personalizados são preservados)

Para usar outro atalho: `NOTES_UBUNTU_SHORTCUT='<Super>F9' ./scripts/install.sh`.
O atalho também pode ser alterado depois em *Configurações → Teclado → Atalhos
de teclado → Atalhos personalizados*.

Rodar o script novamente atualiza a instalação (e reinicia o app, se estiver aberto).

## Desinstalação

```sh
./scripts/uninstall.sh
```

Remove o binário, os ícones, os atalhos de menu/início automático e o atalho de
teclado. As suas tarefas **não** são apagadas.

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
