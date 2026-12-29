#!/usr/bin/env bash
# Monta o pacote morfeu-edge_<versão>_<arquitetura>.deb (ADR-009, H3) para a arquitetura da
# máquina onde roda (amd64 num PC; arm64 no próprio NanoPi R5S com Debian).
#
# Uso: scripts/build-edge-deb.sh [pasta de saída]   (padrão: target/deb)
#   MORFEU_DEB_SKIP_BUILD=1   usa o morfeu-worker já compilado em target/release
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
OUT=${1:-$ROOT/target/deb}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
GIT=$(git rev-parse --short HEAD 2> /dev/null || echo local)
# número de commits antes do hash: as versões crescem e o dpkg (e a atualização
# automática) sabe qual é a mais nova
COUNT=$(git rev-list --count HEAD 2> /dev/null || echo 0)
FULL="$VERSION+$COUNT.g$GIT"
ARCH=$(dpkg --print-architecture)

if [ -z "${MORFEU_DEB_SKIP_BUILD:-}" ]; then
    cargo build --release -p morfeu-worker
fi
[ -f target/release/morfeu-worker ] || { echo "falta target/release/morfeu-worker" >&2; exit 1; }

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
P=$STAGE/morfeu-edge
install -d "$P/DEBIAN" "$P/usr/lib/morfeu-edge" "$P/usr/lib/systemd/system" \
    "$P/etc/morfeu-edge" "$P/usr/share/doc/morfeu-edge"
install -m 0755 -s target/release/morfeu-worker "$P/usr/lib/morfeu-edge/"
install -m 0644 packaging/edge/morfeu-edge.service "$P/usr/lib/systemd/system/"
install -m 0640 packaging/edge/edge.json "$P/etc/morfeu-edge/edge.json"
install -m 0644 packaging/edge/README.md "$P/usr/share/doc/morfeu-edge/README.md"
install -m 0644 packaging/deb/copyright "$P/usr/share/doc/morfeu-edge/copyright"
printf 'morfeu-edge (%s) stable; urgency=medium\n\n  * Versão %s (%s).\n\n -- Engenharia Televisão Atalaia <engenharia@tvatalaia.local>  %s\n' \
    "$FULL" "$VERSION" "$GIT" "$(date -R)" | gzip -9n > "$P/usr/share/doc/morfeu-edge/changelog.gz"

SHL=$STAGE/shl
install -d "$SHL/debian"
printf 'Source: morfeu\n\nPackage: morfeu-edge\nArchitecture: %s\n' "$ARCH" > "$SHL/debian/control"
SHLIBS=$(cd "$SHL" && dpkg-shlibdeps -O "$P/usr/lib/morfeu-edge/morfeu-worker" 2> /dev/null \
    | sed -n 's/^shlibs:Depends=//p')
[ -n "$SHLIBS" ] || { echo "dpkg-shlibdeps não calculou as dependências" >&2; exit 1; }

sed -e "s/@VERSION@/$FULL/" -e "s/@ARCH@/$ARCH/" -e "s/@SHLIBS@/$SHLIBS/" \
    packaging/edge/control.in > "$P/DEBIAN/control"
echo "Installed-Size: $(du -sk "$P" --exclude=DEBIAN | cut -f1)" >> "$P/DEBIAN/control"
install -m 0644 packaging/edge/conffiles "$P/DEBIAN/conffiles"
install -m 0755 packaging/edge/postinst packaging/edge/prerm packaging/edge/postrm "$P/DEBIAN/"

mkdir -p "$OUT"
DEB="$OUT/morfeu-edge_${FULL}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "$P" "$DEB" > /dev/null
echo "$DEB ($(du -h "$DEB" | cut -f1))"
