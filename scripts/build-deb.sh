#!/usr/bin/env bash
# Monta o pacote morfeu_<versão>_amd64.deb (T15.1).
#
# Uso: scripts/build-deb.sh [pasta de saída]   (padrão: target/deb)
#   MORFEU_DEB_SKIP_BUILD=1   usa os binários e o web/dist já compilados
#   MORFEU_DEB_FDKAAC=1       inclui o plugin HE-AAC de packaging/fdkaac/build.sh
#                             (só depois da liberação do jurídico: STATUS.md)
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

if [ -z "${MORFEU_DEB_SKIP_BUILD:-}" ]; then
    cargo build --release -p morfeu-api -p morfeu-worker
    (cd web && npm ci --silent && npm run build --silent)
fi
for f in target/release/morfeu-api target/release/morfeu-worker web/dist/index.html; do
    [ -f "$f" ] || { echo "falta $f (compile antes ou tire MORFEU_DEB_SKIP_BUILD)" >&2; exit 1; }
done

STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
P=$STAGE/morfeu
install -d "$P/DEBIAN" "$P/usr/lib/morfeu" "$P/usr/sbin" "$P/usr/share/morfeu" \
    "$P/usr/lib/systemd/system" "$P/etc/morfeu" "$P/etc/nginx/sites-available" \
    "$P/usr/share/doc/morfeu" "$P/usr/share/snmp/mibs" "$P/usr/share/polkit-1/rules.d"

install -m 0755 -s target/release/morfeu-api target/release/morfeu-worker "$P/usr/lib/morfeu/"
install -m 0755 packaging/bin/morfeuctl packaging/bin/morfeu-update "$P/usr/sbin/"
# motor da legenda automática (o ambiente Python vem de: morfeuctl legenda instalar)
install -m 0755 packaging/caliope/caliope-asr.py "$P/usr/lib/morfeu/"
cp -r web/dist "$P/usr/share/morfeu/web"
install -m 0644 packaging/systemd/morfeu-api.service packaging/systemd/morfeu-backup.service \
    packaging/systemd/morfeu-backup.timer packaging/systemd/morfeu-update.service \
    packaging/systemd/morfeu-update.timer packaging/systemd/morfeu-worker@.service \
    "$P/usr/lib/systemd/system/"
install -m 0644 packaging/polkit/50-morfeu.rules "$P/usr/share/polkit-1/rules.d/50-morfeu.rules"
install -m 0640 packaging/etc/morfeu.env "$P/etc/morfeu/morfeu.env"
install -m 0600 packaging/etc/update.env "$P/etc/morfeu/update.env"
install -m 0644 packaging/nftables/morfeu.nft "$P/etc/morfeu/nftables.nft"
install -m 0644 packaging/nginx/morfeu.conf "$P/etc/nginx/sites-available/morfeu.conf"
install -m 0644 packaging/snmp/MORFEU-MIB.txt "$P/usr/share/snmp/mibs/MORFEU-MIB.txt"
install -m 0644 packaging/README.md "$P/usr/share/doc/morfeu/README.md"
# versões e melhorias, para a Home do painel
python3 scripts/stamp-versions.py "$FULL" "$P/usr/share/morfeu/versoes.json"
chmod 0644 "$P/usr/share/morfeu/versoes.json"
install -m 0644 packaging/deb/copyright "$P/usr/share/doc/morfeu/copyright"
printf 'morfeu (%s) stable; urgency=medium\n\n  * Versão %s (%s).\n\n -- Engenharia Televisão Atalaia <engenharia@tvatalaia.local>  %s\n' \
    "$FULL" "$VERSION" "$GIT" "$(date -R)" | gzip -9n > "$P/usr/share/doc/morfeu/changelog.gz"
install -d "$P/usr/lib/morfeu/gstreamer-1.0"
if [ -n "${MORFEU_DEB_FDKAAC:-}" ]; then
    install -m 0644 target/gst-plugins/libgstfdkaac.so "$P/usr/lib/morfeu/gstreamer-1.0/"
fi

# dependências das bibliotecas, como o dpkg-shlibdeps calcula
SHL=$STAGE/shl
install -d "$SHL/debian"
printf 'Source: morfeu\n\nPackage: morfeu\nArchitecture: amd64\n' > "$SHL/debian/control"
SHLIBS=$(cd "$SHL" && dpkg-shlibdeps -O "$P/usr/lib/morfeu/morfeu-api" "$P/usr/lib/morfeu/morfeu-worker" 2> /dev/null \
    | sed -n 's/^shlibs:Depends=//p')
[ -n "$SHLIBS" ] || { echo "dpkg-shlibdeps não calculou as dependências" >&2; exit 1; }

sed -e "s/@VERSION@/$FULL/" -e "s/@SHLIBS@/$SHLIBS/" packaging/deb/control.in > "$P/DEBIAN/control"
echo "Installed-Size: $(du -sk "$P" --exclude=DEBIAN | cut -f1)" >> "$P/DEBIAN/control"
install -m 0644 packaging/deb/conffiles "$P/DEBIAN/conffiles"
install -m 0755 packaging/deb/postinst packaging/deb/prerm packaging/deb/postrm "$P/DEBIAN/"

install -d "$OUT"
DEB="$OUT/morfeu_${FULL}_amd64.deb"
dpkg-deb --root-owner-group -Zxz --build "$P" "$DEB" > /dev/null
echo "$DEB ($(du -h "$DEB" | cut -f1))"
