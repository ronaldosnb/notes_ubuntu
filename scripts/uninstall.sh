#!/usr/bin/env bash
# Remove o Notes Ubuntu do usuário atual. Os dados (tarefas) são preservados.
#
# Variáveis de ambiente opcionais:
#   NOTES_UBUNTU_SKIP_GSETTINGS=1    não mexe nos atalhos nem nas extensões do GNOME
set -euo pipefail

APP_ID="io.github.ronaldosnb.NotesUbuntu"
BIN_NAME="notes-ubuntu"
SHORTCUT_NAME="Notes Ubuntu"
EXT_UUID="notes-ubuntu@ronaldosnb.github.io"

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"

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

# 2. Atalho de teclado --------------------------------------------------------
if [[ "${NOTES_UBUNTU_SKIP_GSETTINGS:-0}" == "1" ]]; then
    :
elif command -v gsettings >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
    info "Removendo atalho de teclado \"$SHORTCUT_NAME\""
    python3 "$ROOT/scripts/gnome_shortcut.py" remove "$SHORTCUT_NAME" >/dev/null \
        || warn "não foi possível remover o atalho de teclado."
else
    warn "gsettings ou python3 não encontrado; atalho de teclado não removido."
fi

# 3. Extensão do GNOME Shell --------------------------------------------------
if [[ "${NOTES_UBUNTU_SKIP_GSETTINGS:-0}" != "1" ]]; then
    info "Desativando extensão $EXT_UUID"
    if command -v gnome-extensions >/dev/null 2>&1; then
        gnome-extensions disable "$EXT_UUID" >/dev/null 2>&1 || true
    fi
    if command -v gsettings >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
        python3 "$ROOT/scripts/gnome_extension.py" disable "$EXT_UUID" \
            || warn "não foi possível remover a extensão da lista de extensões ativas."
    fi
fi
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
echo "Notes Ubuntu removido."
if [[ -d "$USER_DATA" ]]; then
    echo "  Suas tarefas foram mantidas em: $USER_DATA"
    echo "  Para apagá-las também: rm -r \"$USER_DATA\""
else
    echo "  Nenhum dado de usuário encontrado em $USER_DATA."
fi
