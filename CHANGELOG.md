# Changelog

Todas as mudanças relevantes deste projeto ficam registradas aqui.

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/)
e o projeto usa [Versionamento Semântico](https://semver.org/lang/pt-BR/).

## [Não lançado]

## [0.1.0] - 2026-12-11

Primeira versão pública.

### Adicionado

- Ícone na barra superior do GNOME (extensão do GNOME Shell incluída): um
  clique mostra ou oculta a lista de tarefas.
- Atalho global **Super+Alt+N** para mostrar/ocultar a janela.
- Janela compacta que se esconde com **Esc** ou ao clicar fora, e pode ser
  movida e redimensionada sem fechar; o tamanho é lembrado. O botão **X**
  encerra o app.
- Adicionar tarefas; marcar move a tarefa para **Concluídas** e desmarcar a
  devolve à lista; **Limpar** remove as concluídas, com "Desfazer".
- Reordenar arrastando ou com **Alt+↑ / Alt+↓**.
- Textos longos recolhidos em uma linha, expandidos ao passar o mouse.
- Prioridade (Baixa, Média, Alta), indicada por um ponto colorido na lista.
- Diálogo de detalhes da tarefa: título editável, prioridade, prazo com
  calendário, uma categoria reutilizável, descrição com imagens (colar com
  Ctrl+V, arrastar arquivos ou "Adicionar imagem"), datas de criação e
  conclusão, e excluir com "Desfazer".
- Dados locais em `~/.local/share/notes-ubuntu/tasks.json` (gravação atômica;
  arquivo ilegível é preservado, nunca sobrescrito) e imagens em `images/`,
  ao lado dele.
- Instância única com linha de comando `--toggle`, `--background`, `--quit`,
  `--setup` e `--cleanup`; início automático ao entrar na sessão.
- Pacote `.deb` para Ubuntu 26.04 e repositório APT para receber atualizações
  com `sudo apt upgrade`.

[Não lançado]: https://github.com/ronaldosnb/notes_ubuntu/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/ronaldosnb/notes_ubuntu/releases/tag/v0.1.0
