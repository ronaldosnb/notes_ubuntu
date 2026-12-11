#!/usr/bin/env bash
# Remove o Notes Ubuntu do usuário atual. Os dados (tarefas) são preservados.
#
# Variáveis de ambiente opcionais:
#   NOTES_UBUNTU_SKIP_GSETTINGS=1    não roda `notes-ubuntu --cleanup` (não mexe no atalho
#                                    nem na lista de extensões ativas do GNOME)
set -euo pipefail

APP_ID="io.github.ronaldosnb.NotesUbuntu"
BIN_NAME="notes-ubuntu"
SHORTCUT_NAME="Notes Ubuntu"
EXT_UUID="notes-ubuntu@ronaldosnb.github.io"

BIN_DIR="$HOME/.local/bin"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
ICON_ROOT="$DATA_HOME/icons/hicolor"
APPS_DIR="$DATA_HOME/applications"
AUTOSTART_DIR="$CONFIG_HOME/autostart"
EXT_DIR="$DATA_HOME/gnome-shell/extensions/$EXT_UUID"
BIN="$BIN_DIR/$BIN_NAME"
USER_DATA="$DATA_HOME/$BIN_NAME"

info() { printf '==> %s\n' "$*"; }
warn() { printf 'aviso: %s\n' "$*" >&2; }

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    printf 'erro: não execute este script como root/sudo.\n' >&2
    exit 1
fi

is_running() { pgrep -u "$(id -u)" -x "$BIN_NAME" >/dev/null 2>&1; }

# 1. Encerra a instância em execução ------------------------------------------
if is_running; then
    info "Encerrando a instância em execução"
    if [[ -x "$BIN" ]]; then
        "$BIN" --quit >/dev/null 2>&1 || true
    fi
    for _ in $(seq 50); do
        is_running || break
        sleep 0.1
    done
    if is_running; then warn "o app ainda está em execução; feche-o manualmente."; fi
fi

# 2. Configuração do GNOME (atalho e ativação da extensão) ---------------------
# `notes-ubuntu --cleanup` remove o atalho, desativa a extensão e apaga o
# marcador de primeira execução; precisa rodar antes de apagar o binário.
if [[ "${NOTES_UBUNTU_SKIP_GSETTINGS:-0}" == "1" ]]; then
    :
elif [[ -x "$BIN" ]]; then
    info "Removendo atalho e desativando a extensão ($BIN_NAME --cleanup)"
    "$BIN" --cleanup \
        || warn "'$BIN --cleanup' falhou; remova o atalho \"$SHORTCUT_NAME\" em Configurações → Teclado e desative a extensão $EXT_UUID no app Extensões."
else
    warn "$BIN não encontrado; atalho \"$SHORTCUT_NAME\" e ativação da extensão não removidos."
fi

# 3. Extensão do GNOME Shell --------------------------------------------------
if [[ -d "$EXT_DIR" ]]; then
    info "Removendo extensão em $EXT_DIR"
    rm -rf -- "$EXT_DIR"
fi

# 4. Arquivos instalados ------------------------------------------------------
info "Removendo arquivos instalados"
rm -f -- \
    "$BIN" \
    "$APPS_DIR/$APP_ID.desktop" \
    "$AUTOSTART_DIR/$BIN_NAME-autostart.desktop" \
    "$ICON_ROOT/scalable/apps/$APP_ID.svg" \
    "$ICON_ROOT/symbolic/apps/$BIN_NAME-symbolic.svg"

if [[ -f "$ICON_ROOT/icon-theme.cache" ]] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -f -t "$ICON_ROOT" >/dev/null 2>&1 || true
fi
if [[ -d "$APPS_DIR" ]] && command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$APPS_DIR" >/dev/null 2>&1 || true
fi

# 5. Resumo -------------------------------------------------------------------
echo
echo "Notes Ubuntu removido de ~/.local."
if command -v dpkg-query >/dev/null 2>&1 \
    && [[ "$(dpkg-query -W -f='${db:Status-Status}' "$BIN_NAME" 2>/dev/null)" == "installed" ]]; then
    echo "  O pacote .deb continua instalado no sistema; para removê-lo: sudo apt remove $BIN_NAME"
    if [[ "${NOTES_UBUNTU_SKIP_GSETTINGS:-0}" != "1" ]]; then
        echo "  (o app do pacote reconfigura o atalho e a extensão na próxima vez que abrir)."
    fi
fi
if [[ -d "$USER_DATA" ]]; then
    echo "  Suas tarefas foram mantidas em: $USER_DATA"
    echo "  Para apagá-las também: rm -r \"$USER_DATA\""
else
    echo "  Nenhum dado de usuário encontrado em $USER_DATA."
fi
