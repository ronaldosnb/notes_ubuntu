#!/usr/bin/env bash
# Compila e instala o Notes Ubuntu para o usuário atual (sem sudo).
#
# Variáveis de ambiente opcionais:
#   NOTES_UBUNTU_SHORTCUT=<atalho>   atalho global (padrão: <Super><Alt>n)
#   NOTES_UBUNTU_SKIP_BUILD=1        não roda `cargo build` (usa o binário existente)
#   NOTES_UBUNTU_SKIP_GSETTINGS=1    não roda `notes-ubuntu --setup` (atalho e ativação da
#                                    extensão) e grava o marcador de primeira execução para
#                                    que o app também não configure o GNOME sozinho
set -euo pipefail

APP_ID="io.github.ronaldosnb.NotesUbuntu"
BIN_NAME="notes-ubuntu"
SHORTCUT="${NOTES_UBUNTU_SHORTCUT:-<Super><Alt>n}"
EXT_UUID="notes-ubuntu@ronaldosnb.github.io"

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"

BIN_DIR="$HOME/.local/bin"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
ICON_ROOT="$DATA_HOME/icons/hicolor"
APPS_DIR="$DATA_HOME/applications"
AUTOSTART_DIR="$CONFIG_HOME/autostart"
EXT_SRC="$ROOT/gnome-extension/$EXT_UUID"
EXT_DIR="$DATA_HOME/gnome-shell/extensions/$EXT_UUID"
BIN="$BIN_DIR/$BIN_NAME"
SETUP_MARKER="${NOTES_UBUNTU_SETUP:-$CONFIG_HOME/$BIN_NAME/setup.json}"

ICONS=(
    "scalable/apps/$APP_ID.svg"
)
# Ícone simbólico do antigo ícone de bandeja (StatusNotifierItem); hoje a
# extensão do GNOME Shell traz a sua própria cópia.
OLD_ICONS=(
    "symbolic/apps/$BIN_NAME-symbolic.svg"
)

info() { printf '==> %s\n' "$*"; }
warn() { printf 'aviso: %s\n' "$*" >&2; }
die() { printf 'erro: %s\n' "$*" >&2; exit 1; }

if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
    die "não execute este script como root/sudo; ele instala apenas para o seu usuário."
fi

# O pacote .deb instala a extensão em /usr/share; a cópia em ~/.local tem
# prioridade sobre ela, e o binário em ~/.local/bin costuma vir antes no PATH.
if command -v dpkg-query >/dev/null 2>&1 \
    && [[ "$(dpkg-query -W -f='${db:Status-Status}' "$BIN_NAME" 2>/dev/null)" == "installed" ]]; then
    warn "o pacote .deb '$BIN_NAME' está instalado no sistema. Esta instalação em ~/.local"
    warn "vai sobrepor o binário e a extensão do pacote para o seu usuário. Para voltar a"
    warn "usar só o pacote, rode scripts/uninstall.sh depois."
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
for icon in "${OLD_ICONS[@]}"; do
    rm -f -- "$ICON_ROOT/$icon"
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

# 5. Extensão do GNOME Shell (ícone na barra superior) ------------------------
[[ -f "$EXT_SRC/metadata.json" && -f "$EXT_SRC/extension.js" ]] \
    || die "extensão não encontrada em $EXT_SRC"

# O Shell em execução já conhece a extensão? (Só relê a pasta no login.)
ext_known=0
if command -v gnome-extensions >/dev/null 2>&1 \
    && gnome-extensions info "$EXT_UUID" >/dev/null 2>&1; then
    ext_known=1
fi

info "Instalando extensão do GNOME Shell em $EXT_DIR"
mkdir -p "$(dirname -- "$EXT_DIR")"
ext_tmp="$(mktemp -d "$(dirname -- "$EXT_DIR")/.$EXT_UUID.XXXXXX")"
cp -R -- "$EXT_SRC/." "$ext_tmp/"
chmod -R u=rwX,go=rX "$ext_tmp"
rm -rf -- "$EXT_DIR"
mv -- "$ext_tmp" "$EXT_DIR"

# 6. Configuração do GNOME (ativar a extensão e o atalho global) ------------------
# Feita pelo próprio binário (`notes-ubuntu --setup`), que também grava o
# marcador de primeira execução para o app não refazê-la sozinho.
ext_status="não ativada"
shortcut_status="não configurado"
if [[ "${NOTES_UBUNTU_SKIP_GSETTINGS:-0}" == "1" ]]; then
    ext_status="instalada, não ativada (NOTES_UBUNTU_SKIP_GSETTINGS=1); ative com: gnome-extensions enable $EXT_UUID"
    shortcut_status="ignorado (NOTES_UBUNTU_SKIP_GSETTINGS=1)"
    # Sem o marcador, a primeira execução do app configuraria o GNOME mesmo assim.
    if [[ ! -e "$SETUP_MARKER" ]]; then
        mkdir -p "$(dirname -- "$SETUP_MARKER")"
        printf '{"version":1}\n' > "$SETUP_MARKER"
    fi
else
    info "Ativando a extensão e registrando o atalho $SHORTCUT ($BIN_NAME --setup)"
    if NOTES_UBUNTU_SHORTCUT="$SHORTCUT" "$BIN" --setup; then
        ext_status="ativada"
        shortcut_status="$SHORTCUT"
    else
        warn "'$BIN --setup' falhou; ative a extensão no app Extensões e configure o atalho em Configurações → Teclado."
    fi
fi

# 7. Reinicia a instância em execução -----------------------------------------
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

# 8. Resumo -------------------------------------------------------------------
echo
echo "Notes Ubuntu instalado com sucesso."
echo "  Binário:           $BIN"
echo "  Lançador:          $APPS_DIR/$APP_ID.desktop"
echo "  Início automático: $AUTOSTART_DIR/$BIN_NAME-autostart.desktop"
echo "  Extensão:          $EXT_DIR ($ext_status)"
echo "  Atalho:            $shortcut_status"
if [[ "$restarted" == "1" ]]; then
    echo "  O app foi reiniciado com a nova versão."
elif [[ "$was_running" == "0" ]]; then
    echo "  Para iniciar agora: abra \"Notes Ubuntu\" no menu de aplicativos (ou rode '$BIN')."
fi
echo
if [[ "$ext_known" == "0" ]]; then
    echo "  IMPORTANTE: na primeira instalação, saia da sessão e entre de novo"
    echo "  (logout/login) para o ícone aparecer na barra superior (Wayland)."
else
    echo "  Mudanças na extensão do ícone passam a valer no próximo login."
fi
if [[ "$shortcut_status" == "$SHORTCUT" ]]; then
    echo "  O atalho $SHORTCUT já funciona agora, sem precisar sair da sessão."
fi
