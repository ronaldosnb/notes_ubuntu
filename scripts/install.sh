#!/usr/bin/env bash
# Compila e instala o Notes Ubuntu para o usuário atual (sem sudo).
#
# Variáveis de ambiente opcionais:
#   NOTES_UBUNTU_SHORTCUT=<atalho>   atalho global (padrão: <Super><Alt>n)
#   NOTES_UBUNTU_SKIP_BUILD=1        não roda `cargo build` (usa o binário existente)
#   NOTES_UBUNTU_SKIP_GSETTINGS=1    não registra o atalho no GNOME
set -euo pipefail

APP_ID="io.github.ronaldosnb.NotesUbuntu"
BIN_NAME="notes-ubuntu"
SHORTCUT_NAME="Notes Ubuntu"
SHORTCUT="${NOTES_UBUNTU_SHORTCUT:-<Super><Alt>n}"

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"

BIN_DIR="$HOME/.local/bin"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
ICON_ROOT="$DATA_HOME/icons/hicolor"
APPS_DIR="$DATA_HOME/applications"
AUTOSTART_DIR="$CONFIG_HOME/autostart"
BIN="$BIN_DIR/$BIN_NAME"

ICONS=(
    "scalable/apps/$APP_ID.svg"
    "symbolic/apps/$BIN_NAME-symbolic.svg"
)

info() { printf '==> %s\n' "$*"; }
warn() { printf 'aviso: %s\n' "$*" >&2; }
die() { printf 'erro: %s\n' "$*" >&2; exit 1; }

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    die "não execute este script como root/sudo; ele instala apenas para o seu usuário."
fi

is_running() { pgrep -u "$(id -u)" -x "$BIN_NAME" >/dev/null 2>&1; }

# Caminho do binário para a linha Exec= de um .desktop (aspas se necessário).
desktop_exec_path() {
    local p="$1"
    if [[ "$p" =~ ^[A-Za-z0-9_./+-]+$ ]]; then
        printf '%s' "$p"
    elif [[ "$p" == *[\"\`\$\\]* ]]; then
        die "caminho com caracteres não suportados em arquivos .desktop: $p"
    else
        printf '"%s"' "$p"
    fi
}

# Copia um .desktop trocando "Exec=notes-ubuntu" pelo caminho absoluto.
install_desktop_file() {
    local src="$1" dest="$2" exec_path line
    exec_path="$(desktop_exec_path "$BIN")"
    mkdir -p "$(dirname -- "$dest")"
    {
        while IFS= read -r line || [[ -n "$line" ]]; do
            if [[ "$line" == "Exec=$BIN_NAME" || "$line" == "Exec=$BIN_NAME "* ]]; then
                line="Exec=${exec_path}${line#"Exec=$BIN_NAME"}"
            fi
            printf '%s\n' "$line"
        done < "$src"
    } > "$dest.tmp"
    chmod 644 "$dest.tmp"
    mv -f "$dest.tmp" "$dest"
}

# 1. Compilação ---------------------------------------------------------------
cd "$ROOT"
if [[ "${NOTES_UBUNTU_SKIP_BUILD:-0}" != "1" ]]; then
    command -v cargo >/dev/null 2>&1 \
        || die "cargo não encontrado. Instale com: sudo apt install rustc cargo pkg-config libgtk-4-dev libadwaita-1-dev"
    info "Compilando (cargo build --release)..."
    cargo build --release
fi
BUILT="${CARGO_TARGET_DIR:-$ROOT/target}/release/$BIN_NAME"
[[ -x "$BUILT" ]] || die "binário não encontrado em $BUILT"

was_running=0
if is_running; then was_running=1; fi

# 2. Binário ------------------------------------------------------------------
info "Instalando binário em $BIN"
install -Dm755 "$BUILT" "$BIN"
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) warn "$BIN_DIR não está no PATH; faça logout/login ou adicione-o ao PATH para usar '$BIN_NAME' no terminal." ;;
esac

# 3. Ícones -------------------------------------------------------------------
info "Instalando ícones em $ICON_ROOT"
for icon in "${ICONS[@]}"; do
    install -Dm644 "$ROOT/assets/icons/hicolor/$icon" "$ICON_ROOT/$icon"
done
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -f -t "$ICON_ROOT" >/dev/null 2>&1 || true
fi

# 4. Lançador e início automático ---------------------------------------------
info "Instalando lançador e início automático"
install_desktop_file "$ROOT/data/$APP_ID.desktop" "$APPS_DIR/$APP_ID.desktop"
install_desktop_file "$ROOT/data/$BIN_NAME-autostart.desktop" "$AUTOSTART_DIR/$BIN_NAME-autostart.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$APPS_DIR" >/dev/null 2>&1 || true
fi

# 5. Atalho de teclado global -------------------------------------------------
shortcut_status="não configurado"
if [[ "${NOTES_UBUNTU_SKIP_GSETTINGS:-0}" == "1" ]]; then
    shortcut_status="ignorado (NOTES_UBUNTU_SKIP_GSETTINGS=1)"
elif ! command -v gsettings >/dev/null 2>&1 || ! command -v python3 >/dev/null 2>&1; then
    warn "gsettings ou python3 não encontrado; atalho de teclado não configurado."
else
    info "Registrando atalho $SHORTCUT"
    if python3 "$ROOT/scripts/gnome_shortcut.py" install \
        "$SHORTCUT_NAME" "$(printf '%q' "$BIN") --toggle" "$SHORTCUT" >/dev/null; then
        shortcut_status="$SHORTCUT"
    else
        warn "não foi possível registrar o atalho de teclado."
    fi
fi

# 6. Reinicia a instância em execução -----------------------------------------
restarted=0
if [[ "$was_running" == "1" ]]; then
    info "Reiniciando a instância em execução"
    "$BIN" --quit >/dev/null 2>&1 || true
    for _ in $(seq 50); do
        is_running || break
        sleep 0.1
    done
    if is_running; then
        warn "a instância anterior não encerrou; reinicie o app manualmente."
    elif setsid -f nohup "$BIN" --background >/dev/null 2>&1 </dev/null; then
        restarted=1
    else
        warn "não foi possível reiniciar o app."
    fi
fi

# 7. Resumo -------------------------------------------------------------------
echo
echo "Notes Ubuntu instalado com sucesso."
echo "  Binário:           $BIN"
echo "  Lançador:          $APPS_DIR/$APP_ID.desktop"
echo "  Início automático: $AUTOSTART_DIR/$BIN_NAME-autostart.desktop"
echo "  Atalho:            $shortcut_status"
if [[ "$restarted" == "1" ]]; then
    echo "  O app foi reiniciado com a nova versão."
elif [[ "$was_running" == "0" ]]; then
    echo "  Para iniciar agora: abra \"Notes Ubuntu\" no menu de aplicativos (ou rode '$BIN')."
fi
