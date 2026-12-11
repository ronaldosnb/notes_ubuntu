#!/usr/bin/env bash
# Atualiza o repositório APT do Notes Ubuntu (conteúdo do branch gh-pages,
# servido pelo GitHub Pages em https://ronaldosnb.github.io/notes_ubuntu/).
#
# Uso: scripts/apt-repo.sh [--keyring <chaveiro.gpg>] <dir-com-.debs> <dir-do-repo>
#
# - copia os .deb novos para pool/main/n/notes-ubuntu/ (as versões antigas
#   ficam; o apt escolhe a mais nova);
# - regenera dists/stable/main/binary-<arch>/Packages{,.gz} e dists/stable/Release;
# - assina InRelease e Release.gpg com a chave privada em APT_SIGNING_KEY
#   (ASCII-armored; senha opcional em APT_SIGNING_PASSPHRASE), usando um
#   GNUPGHOME temporário;
# - exporta a chave pública para notes-ubuntu-archive-keyring.gpg (binário)
#   e notes-ubuntu-archive-keyring.asc na raiz do repositório;
# - escreve index.html com as instruções de instalação e .nojekyll.
#
# --keyring <chaveiro.gpg>: o chaveiro público que vai dentro do .deb
# (packaging/apt/notes-ubuntu-archive-keyring.gpg). As assinaturas são
# conferidas com ele (para não publicar um repositório que os pacotes
# instalados não conseguiriam verificar) e ele é publicado byte a byte como
# notes-ubuntu-archive-keyring.gpg: assim, quem configura o repositório à mão
# (index.html, README) cria exatamente o mesmo conffile que o pacote instala.
# Sem --keyring, a chave pública é exportada de APT_SIGNING_KEY (testes).
#
# Variáveis opcionais: APT_ARCHITECTURES (padrão: "amd64"), APT_SUITE (padrão:
# "stable"), APT_REPO_URL (padrão: https://ronaldosnb.github.io/notes_ubuntu/).
#
# Requer: apt-ftparchive (pacote apt-utils), gpg, gpgv, gzip.
set -euo pipefail

PKG="notes-ubuntu"
COMPONENT="main"
SUITE="${APT_SUITE:-stable}"
ARCHES="${APT_ARCHITECTURES:-amd64}"
REPO_URL="${APT_REPO_URL:-https://ronaldosnb.github.io/notes_ubuntu/}"
KEY_BASENAME="notes-ubuntu-archive-keyring"
ORIGIN="Notes Ubuntu"
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
SOURCES_TEMPLATE="$SCRIPT_DIR/../packaging/apt/notes-ubuntu.sources"

die() { printf 'erro: %s\n' "$*" >&2; exit 1; }
info() { printf '==> %s\n' "$*" >&2; }

pkg_keyring=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --keyring) [[ $# -ge 2 ]] || die "--keyring precisa de um arquivo"; pkg_keyring="$(realpath -- "$2")"; shift 2 ;;
        -h|--help) sed -n '2,25p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        --) shift; break ;;
        -*) die "opção desconhecida: $1" ;;
        *) break ;;
    esac
done
[[ $# -eq 2 ]] || die "uso: $0 [--keyring <chaveiro.gpg>] <dir-com-.debs> <dir-do-repo>"
[[ -z "$pkg_keyring" || -s "$pkg_keyring" ]] || die "chaveiro não encontrado: $pkg_keyring"
DEB_DIR="$(realpath -- "$1")"
REPO="$(realpath -- "$2")"
[[ -d "$DEB_DIR" ]] || die "diretório de .debs não existe: $DEB_DIR"
[[ -d "$REPO" ]] || die "diretório do repositório não existe: $REPO"

for tool in apt-ftparchive gpg gpgv gzip dpkg-deb; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool não encontrado (apt-ftparchive vem do pacote apt-utils)."
done
[[ -n "${APT_SIGNING_KEY:-}" ]] || die "APT_SIGNING_KEY não definida (chave privada ASCII-armored)."
[[ -f "$SOURCES_TEMPLATE" ]] || die "não encontrado: $SOURCES_TEMPLATE"

# 1. Pool ---------------------------------------------------------------------
POOL_REL="pool/$COMPONENT/${PKG:0:1}/$PKG"
mkdir -p "$REPO/$POOL_REL"
shopt -s nullglob
debs=("$DEB_DIR"/*.deb)
shopt -u nullglob
[[ ${#debs[@]} -gt 0 ]] || die "nenhum .deb em $DEB_DIR"
for deb in "${debs[@]}"; do
    name="$(dpkg-deb -f "$deb" Package)"
    [[ "$name" == "$PKG" ]] || die "$deb é do pacote '$name', não '$PKG'"
    dest="$REPO/$POOL_REL/$(basename -- "$deb")"
    if [[ -e "$dest" ]]; then
        # Um .deb já publicado não pode mudar: os clientes têm o hash antigo.
        cmp -s "$deb" "$dest" || die "$(basename -- "$deb") já existe no pool com conteúdo diferente; aumente a versão."
        info "Já no pool: $(basename -- "$deb")"
    else
        info "Adicionando ao pool: $(basename -- "$deb")"
        install -m644 "$deb" "$dest"
    fi
done

# 2. Índices ------------------------------------------------------------------
DIST="dists/$SUITE"
cd "$REPO"
rm -f "$DIST/Release" "$DIST/InRelease" "$DIST/Release.gpg"
for arch in $ARCHES; do
    bin="$DIST/$COMPONENT/binary-$arch"
    mkdir -p "$bin"
    info "Gerando $bin/Packages"
    apt-ftparchive --arch "$arch" packages "pool/$COMPONENT" > "$bin/Packages.tmp"
    mv -f "$bin/Packages.tmp" "$bin/Packages"
    gzip -9 -n -c "$bin/Packages" > "$bin/Packages.gz"
done

info "Gerando $DIST/Release"
release_tmp="$(mktemp)"
apt-ftparchive \
    -o "APT::FTPArchive::Release::Origin=$ORIGIN" \
    -o "APT::FTPArchive::Release::Label=$ORIGIN" \
    -o "APT::FTPArchive::Release::Suite=$SUITE" \
    -o "APT::FTPArchive::Release::Codename=$SUITE" \
    -o "APT::FTPArchive::Release::Architectures=$ARCHES" \
    -o "APT::FTPArchive::Release::Components=$COMPONENT" \
    -o "APT::FTPArchive::Release::Description=Repositório APT do Notes Ubuntu" \
    release "$DIST" > "$release_tmp"
install -m644 "$release_tmp" "$DIST/Release"
rm -f "$release_tmp"

# 3. Assinatura ---------------------------------------------------------------
GNUPGHOME="$(mktemp -d)"
export GNUPGHOME
cleanup() { gpgconf --kill all >/dev/null 2>&1 || true; rm -rf -- "$GNUPGHOME"; }
trap cleanup EXIT
chmod 700 "$GNUPGHOME"

info "Importando a chave de assinatura (GNUPGHOME temporário)"
printf '%s\n' "$APT_SIGNING_KEY" | gpg --batch --quiet --import 2>/dev/null \
    || die "não foi possível importar APT_SIGNING_KEY."
fpr="$(gpg --batch --with-colons --list-secret-keys | awk -F: '$1 == "fpr" { print $10; exit }')"
[[ -n "$fpr" ]] || die "APT_SIGNING_KEY não contém uma chave privada."
[[ "$(gpg --batch --with-colons --list-secret-keys | awk -F: '$1 == "sec"' | wc -l)" -eq 1 ]] \
    || die "APT_SIGNING_KEY deve conter exatamente uma chave privada."
info "Assinando com $fpr"

sign_opts=(--batch --yes --pinentry-mode loopback --digest-algo SHA512 --local-user "$fpr")
if [[ -n "${APT_SIGNING_PASSPHRASE:-}" ]]; then
    printf '%s' "$APT_SIGNING_PASSPHRASE" > "$GNUPGHOME/passphrase"
    chmod 600 "$GNUPGHOME/passphrase"
    sign_opts+=(--passphrase-file "$GNUPGHOME/passphrase")
fi
gpg "${sign_opts[@]}" --clearsign --output "$DIST/InRelease" "$DIST/Release"
gpg "${sign_opts[@]}" --armor --detach-sign --output "$DIST/Release.gpg" "$DIST/Release"
chmod 644 "$DIST/InRelease" "$DIST/Release.gpg"

info "Exportando a chave pública"
if [[ -n "$pkg_keyring" ]]; then
    install -m644 "$pkg_keyring" "$KEY_BASENAME.gpg"
else
    gpg --batch --export --export-options export-minimal "$fpr" > "$KEY_BASENAME.gpg"
fi
gpg --batch --armor --export --export-options export-minimal "$fpr" > "$KEY_BASENAME.asc"
chmod 644 "$KEY_BASENAME.gpg" "$KEY_BASENAME.asc"

# Confere as assinaturas com o chaveiro publicado (o mesmo do pacote, com --keyring).
keyring="$REPO/$KEY_BASENAME.gpg"
gpgv --keyring "$keyring" "$DIST/InRelease" >/dev/null 2>&1 \
    || die "InRelease não é verificável com ${pkg_keyring:-$keyring} (a chave de APT_SIGNING_KEY é outra?)"
gpgv --keyring "$keyring" "$DIST/Release.gpg" "$DIST/Release" >/dev/null 2>&1 \
    || die "Release.gpg não é verificável com ${pkg_keyring:-$keyring}"

# 4. Página inicial -----------------------------------------------------------
touch .nojekyll
html_escape() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
sources_content="$(html_escape < "$SOURCES_TEMPLATE")"
keyring_path="$(sed -n 's/^Signed-By:[[:space:]]*//p' "$SOURCES_TEMPLATE")"
[[ "$keyring_path" == /* ]] || die "Signed-By ausente em $SOURCES_TEMPLATE"
latest="$(awk '/^Version: / { print $2 }' "$DIST/$COMPONENT/binary-${ARCHES%% *}/Packages" | sort -V | tail -n1)"
cat > index.html <<EOF
<!DOCTYPE html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Notes Ubuntu — repositório APT</title>
<style>
body { font-family: system-ui, sans-serif; max-width: 46rem; margin: 2rem auto; padding: 0 1rem; line-height: 1.5; }
pre { background: #f4f4f4; padding: .75rem 1rem; overflow-x: auto; border-radius: 6px; }
code { font-family: ui-monospace, monospace; }
</style>
</head>
<body>
<h1>Notes Ubuntu — repositório APT</h1>
<p>Checklist de atividades na barra superior do Ubuntu 26.04 (GNOME).
Código-fonte: <a href="https://github.com/ronaldosnb/notes_ubuntu">github.com/ronaldosnb/notes_ubuntu</a>.
Versão mais recente: <code>${latest:-?}</code>.</p>

<h2>Instalação</h2>
<p>Baixe o <code>.deb</code> da <a href="https://github.com/ronaldosnb/notes_ubuntu/releases/latest">última versão</a>
e instale-o. O pacote já configura este repositório, e as atualizações chegam pelo <code>sudo apt update &amp;&amp; sudo apt upgrade</code>:</p>
<pre><code>sudo apt install ./notes-ubuntu_*_amd64.deb</code></pre>

<p>Ou configure o repositório manualmente e instale pelo apt:</p>
<pre><code>sudo install -d -m 0755 $(dirname -- "$keyring_path")
sudo wget -qO $keyring_path ${REPO_URL}$KEY_BASENAME.gpg
sudo tee /etc/apt/sources.list.d/notes-ubuntu.sources &gt;/dev/null &lt;&lt;'SOURCES'
${sources_content}
SOURCES
sudo apt update
sudo apt install notes-ubuntu</code></pre>

<p>Depois de instalar, saia da sessão e entre de novo para o ícone aparecer na barra superior.</p>

<h2>Remoção</h2>
<pre><code>notes-ubuntu --cleanup   # opcional: remove o atalho e a ativação da extensão do seu usuário
sudo apt remove notes-ubuntu   # mantém a fonte APT; use "apt purge" para apagá-la também</code></pre>

<h2>Chave de assinatura</h2>
<p>Impressão digital: <code>$fpr</code><br>
<a href="$KEY_BASENAME.asc">$KEY_BASENAME.asc</a> · <a href="$KEY_BASENAME.gpg">$KEY_BASENAME.gpg</a></p>
</body>
</html>
EOF
chmod 644 index.html

info "Repositório atualizado em $REPO"
