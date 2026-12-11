#!/usr/bin/env bash
# Gera o pacote .deb do Notes Ubuntu (cargo build --release + cargo deb) e
# imprime o caminho do arquivo gerado na última linha da saída padrão.
#
# Uso: scripts/build-deb.sh [--no-keyring] [--no-build] [-- <opções do cargo deb>]
#
#   (padrão)      pacote publicado: inclui a fonte APT
#                 (/etc/apt/sources.list.d/notes-ubuntu.sources) e o chaveiro
#                 público (packaging/apt/notes-ubuntu-archive-keyring.gpg),
#                 que precisa existir, além do LICENSE.
#   --no-keyring  pacote só para testes locais, sem a fonte APT nem o chaveiro
#                 (o mesmo que NOTES_UBUNTU_DEB_NO_KEYRING=1).
#   --no-build    não compila; usa o binário já existente em target/release.
#
# Requer: cargo, cargo-deb (cargo install cargo-deb --locked) e dpkg-shlibdeps
# (pacote dpkg-dev), usado para calcular as dependências.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
KEYRING="packaging/apt/notes-ubuntu-archive-keyring.gpg"
DEB_CHANGELOG="packaging/debian/changelog"

die() { printf 'erro: %s\n' "$*" >&2; exit 1; }
info() { printf '==> %s\n' "$*" >&2; }

no_keyring="${NOTES_UBUNTU_DEB_NO_KEYRING:-0}"
build=1
extra=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-keyring) no_keyring=1 ;;
        --no-build) build=0 ;;
        --) shift; extra=("$@"); break ;;
        -h|--help) sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "opção desconhecida: $1 (veja --help)" ;;
    esac
    shift
done

cd "$ROOT"

command -v cargo >/dev/null 2>&1 || die "cargo não encontrado."
cargo deb --version >/dev/null 2>&1 \
    || die "cargo-deb não encontrado. Instale com: cargo install cargo-deb --locked"
command -v dpkg-shlibdeps >/dev/null 2>&1 \
    || die "dpkg-shlibdeps não encontrado. Instale com: sudo apt install dpkg-dev"

# A versão do changelog Debian precisa acompanhar a do Cargo.toml.
version="$(sed -n '/^\[package\]/,/^\[/{s/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p}' Cargo.toml | head -n1)"
[[ -n "$version" ]] || die "não foi possível ler a versão em Cargo.toml"
deb_version="$(sed -n '1s/^notes-ubuntu (\([^)]*\)).*/\1/p' "$DEB_CHANGELOG")"
[[ "${deb_version%-*}" == "$version" ]] \
    || die "$DEB_CHANGELOG começa com a versão '$deb_version', mas Cargo.toml tem '$version'. Acrescente uma entrada '$version-1' no topo de $DEB_CHANGELOG."

# packaging/debian/copyright (DEP-5) repete o texto do LICENSE; não podem divergir.
if [[ -f LICENSE ]]; then
    # LICENSE sem as 4 linhas de título/copyright, no formato DEP-5 (recuo de
    # um espaço, linha em branco vira " .") x último parágrafo "License: Expat".
    lic_body="$(tail -n +5 LICENSE | sed -e 's/^[[:space:]]*$/./' -e 's/^/ /')"
    deb_body="$(awk '/^License: Expat$/ { buf = ""; on = 1; next } on { buf = buf $0 "\n" } END { printf "%s", buf }' packaging/debian/copyright)"
    if [[ "$deb_body" != "$lic_body" ]]; then
        die "packaging/debian/copyright não tem o mesmo texto de licença que LICENSE; atualize-o."
    fi
elif [[ "$no_keyring" != "1" ]]; then
    die "LICENSE não encontrado."
fi

variant_args=()
if [[ "$no_keyring" == "1" ]]; then
    info "Gerando pacote de teste local (sem fonte APT nem chaveiro)"
else
    if [[ ! -s "$KEYRING" ]]; then
        die "chaveiro público não encontrado em $KEYRING.
  Ele é instalado em /etc/apt/keyrings/ e permite ao apt verificar o repositório.
  Exporte a chave pública de assinatura (formato binário, não ASCII-armored) com:
    gpg --export <FINGERPRINT> > $KEYRING
  Para um pacote só de teste local, use: $0 --no-keyring"
    fi
    if head -c 64 "$KEYRING" | grep -q -- '-----BEGIN PGP'; then
        die "$KEYRING está em ASCII-armored; o apt espera o formato binário. Gere com: gpg --export <FINGERPRINT> > $KEYRING"
    fi
    variant_args=(--variant apt)
fi

if [[ "$build" == "1" ]]; then
    info "Compilando (cargo build --release --locked)"
    cargo build --release --locked >&2
fi

info "Empacotando (cargo deb)"
out="$(cargo deb --no-build --locked "${variant_args[@]}" "${extra[@]}")"
deb="$(printf '%s\n' "$out" | tail -n1)"
[[ -f "$deb" ]] || die "cargo deb não informou o .deb gerado (saída: $out)"
printf '%s\n' "$deb"
