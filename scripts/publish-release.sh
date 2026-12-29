#!/usr/bin/env bash
# Publica uma versão do Morfeu no GitHub Releases: o pacote .deb e o .sha256. Os servidores
# com a atualização automática ligada (morfeu-update.timer) instalam em até 5 minutos.
#
# Uso: scripts/publish-release.sh [notas]
#   MORFEU_DEB_SKIP_BUILD=1   usa os binários já compilados (como no build-deb.sh)
# Precisa do `gh` com acesso de escrita ao repositório.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO=${MORFEU_RELEASE_REPO:-tvatalaia/morfeu}
NOTES=${1:-}

[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "há alterações sem commit" >&2; exit 1; }
git fetch -q origin
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] \
    || { echo "o commit atual não é o origin/main: faça o push antes" >&2; exit 1; }

DEB=$(scripts/build-deb.sh | tail -1 | cut -d' ' -f1)
NAME=$(basename "$DEB")
VERSION=$(dpkg-deb -f "$DEB" Version)
(cd "$(dirname "$DEB")" && sha256sum "$NAME" > "$NAME.sha256")
TAG="v$VERSION"
[ -n "$NOTES" ] || NOTES=$(git log -1 --format='%s')

echo "publicando $TAG ($NAME)"
REL_ID=$(gh api "repos/$REPO/releases" -f tag_name="$TAG" -f target_commitish="$(git rev-parse HEAD)" \
    -f name="Morfeu $VERSION" -f body="$NOTES" -F make_latest=true --jq .id)
for f in "$DEB" "$DEB.sha256"; do
    gh api -X POST "https://uploads.github.com/repos/$REPO/releases/$REL_ID/assets?name=$(basename "$f")" \
        -H "Content-Type: application/octet-stream" --input "$f" --jq .name > /dev/null
    echo "  enviado $(basename "$f")"
done
echo "pronto: https://github.com/$REPO/releases/tag/$TAG"
