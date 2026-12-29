#!/usr/bin/env bash
# Teste da atualização automática com backup antes de instalar e da reversão, sem root
# e sem GitHub: um GitHub de mentira (python) serve as versões; dpkg-query e apt-get
# são trocados por scripts que só anotam a versão "instalada".
# Confere: backup do banco e do /etc antes de instalar; `morfeuctl reverter` volta o
# pacote e o banco; a versão revertida é pulada; a próxima versão instala.
# Uso: scripts/test-update-revert.sh   (precisa de python3, sqlite3, dpkg-deb, curl)
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
D=$(mktemp -d /tmp/morfeu-update.XXXX)
trap 'kill ${GH:-0} 2> /dev/null || true; [ -n "${KEEP:-}" ] && echo "(mantido em $D)" || rm -rf "$D"' EXIT
mkdir -p "$D/bin" "$D/gh" "$D/etc/morfeu" "$D/data/db" "$D/dpkg"
ARCH=$(dpkg --print-architecture)
ok() { echo "ok - $*"; }
no() { echo "FALHOU - $*" >&2; exit 1; }

# pacotes de mentira, com Package e Version de verdade
pkg() {
    local v=$1 s="$D/stage-$1"
    mkdir -p "$s/DEBIAN"
    printf 'Package: morfeu\nVersion: %s\nArchitecture: %s\nMaintainer: t <t@t>\nDescription: teste\n' "$v" "$ARCH" > "$s/DEBIAN/control"
    dpkg-deb --build -Zgzip "$s" "$D/gh/morfeu_${v}_${ARCH}.deb" > /dev/null
    (cd "$D/gh" && sha256sum "morfeu_${v}_${ARCH}.deb" > "morfeu_${v}_${ARCH}.deb.sha256")
}
V1=0.1.0+10.gaaaaaaa V2=0.1.0+11.gbbbbbbb V3=0.1.0+12.gccccccc
pkg "$V1"; pkg "$V2"; pkg "$V3"
echo "$V2" > "$D/gh/latest"

cat > "$D/gh.py" << 'PY'
import http.server, json, os, sys
root = sys.argv[1]
def assets(ver):
    out = []
    for i, n in enumerate(sorted(os.listdir(root))):
        if n.startswith("morfeu_" + ver + "_"):
            out.append({"id": i + 1, "name": n})
    return out
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, code, body, ctype="application/json"):
        self.send_response(code); self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_GET(self):
        if self.headers.get("Authorization") != "Bearer tok":
            return self.send(401, b'{"message":"Bad credentials"}')
        p = self.path
        if p.endswith("/releases/latest"):
            v = open(os.path.join(root, "latest")).read().strip()
            return self.send(200, json.dumps({"tag_name": "v" + v, "assets": assets(v)}).encode())
        if "/releases/tags/v" in p:
            v = p.split("/releases/tags/v", 1)[1]
            a = assets(v)
            return self.send(200 if a else 404, json.dumps({"tag_name": "v" + v, "assets": a}).encode())
        if "/releases/assets/" in p:
            i = int(p.rsplit("/", 1)[1])
            n = sorted(os.listdir(root))[i - 1]
            return self.send(200, open(os.path.join(root, n), "rb").read(), "application/octet-stream")
        self.send(404, b"{}")
s = http.server.HTTPServer(("127.0.0.1", 0), H)
open(os.path.join(root, "..", "port"), "w").write(str(s.server_port))
s.serve_forever()
PY
python3 "$D/gh.py" "$D/gh" &
GH=$!
for _ in $(seq 50); do [ -s "$D/port" ] && break; sleep 0.1; done

# dpkg-query e apt-get de mentira: a versão instalada fica num arquivo
echo "$V1" > "$D/dpkg/version"
cat > "$D/bin/dpkg-query" << SH
#!/bin/sh
cat "$D/dpkg/version"
SH
cat > "$D/bin/apt-get" << SH
#!/bin/sh
for a; do deb=\$a; done
v=\$(dpkg-deb -f "\$deb" Version) || exit 100
echo "\$v" > "$D/dpkg/version"
echo "\$*" >> "$D/dpkg/apt.log"
SH
chmod +x "$D/bin/"*

sqlite3 "$D/data/db/morfeu.db" "CREATE TABLE channel (name TEXT); INSERT INTO channel VALUES ('PGM');"
echo "MORFEU_LISTEN=127.0.0.1:8080" > "$D/etc/morfeu/morfeu.env"
printf 'MORFEU_UPDATE_TOKEN=tok\nMORFEU_UPDATE_REPO=tvatalaia/morfeu\n' > "$D/etc/morfeu/update.env"
export PATH="$D/bin:$PATH" MORFEU_SEM_ROOT=1 MORFEU_DB_OWNER=""
export MORFEU_UPDATE_ENV="$D/etc/morfeu/update.env" MORFEU_ENV_FILE="$D/etc/morfeu/morfeu.env"
GH_PORT=$(cat "$D/port")
export MORFEU_UPDATE_API="http://127.0.0.1:$GH_PORT" MORFEU_DATA_DIR="$D/data"
export MORFEU_DB_PATH="$D/data/db/morfeu.db" MORFEU_ETC_DIR="$D/etc/morfeu"
export MORFEU_UPDATE_LOCK="$D/lock" MORFEU_UPDATE_BIN="$ROOT/packaging/bin/morfeu-update"
UPD="$ROOT/packaging/bin/morfeu-update"
CTL="$ROOT/packaging/bin/morfeuctl"
result() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$D/data/update-status.json" "$1"; }

# 1) versão nova: backup antes, depois instala
"$UPD" > /dev/null
[ "$(cat "$D/dpkg/version")" = "$V2" ] || no "não instalou $V2"
[ "$(result result)" = instalada ] || no "resultado $(result result)"
B=$(result backup)
[ -f "$B/morfeu.db.gz" ] && [ -f "$B/etc-morfeu.tar.gz" ] || no "backup incompleto em $B"
grep -q "^de=$V1$" "$B/versao.txt" && grep -q "^para=$V2$" "$B/versao.txt" || no "versao.txt errado"
[ "$(gzip -dc "$B/morfeu.db.gz" > "$D/x.db" && sqlite3 "$D/x.db" 'SELECT name FROM channel')" = PGM ] || no "banco do backup"
tar -tzf "$B/etc-morfeu.tar.gz" | grep -q morfeu/update.env || no "/etc no backup"
ok "backup do banco e do /etc antes de instalar a $V2"

# 2) em dia: não faz backup de novo
"$UPD" > /dev/null
[ "$(result result)" = em_dia ] || no "deveria estar em dia"
[ "$(find "$D/data/backup/atualizacoes" -mindepth 1 -maxdepth 1 | wc -l)" = 1 ] || no "backup sem atualização"
ok "em dia, sem backup à toa"

# 3) depois da atualização o banco muda; reverter volta pacote e banco
sqlite3 "$D/data/db/morfeu.db" "INSERT INTO channel VALUES ('NOVO');"
"$CTL" versoes | grep -q "$V2" || no "versoes não lista"
"$CTL" reverter -y > "$D/rev.log" 2>&1 || { cat "$D/rev.log"; no "reverter falhou"; }
[ "$(cat "$D/dpkg/version")" = "$V1" ] || no "não voltou para $V1"
grep -q -- "--allow-downgrades" "$D/dpkg/apt.log" || no "sem --allow-downgrades"
[ "$(sqlite3 "$D/data/db/morfeu.db" 'SELECT count(*) FROM channel')" = 1 ] || no "banco não voltou"
compgen -G "$D/data/db/morfeu.db.antes-da-reversao-*" > /dev/null || no "banco atual não foi guardado"
grep -q "^MORFEU_UPDATE_SKIP=$V2$" "$D/etc/morfeu/update.env" || no "não marcou a $V2 para pular"
ok "reverter: pacote $V1 baixado do GitHub, banco de antes da atualização"

# 4) a versão revertida é pulada; a próxima instala
"$UPD" > /dev/null
[ "$(result result)" = pulada ] && [ "$(cat "$D/dpkg/version")" = "$V1" ] || no "não pulou a $V2"
echo "$V3" > "$D/gh/latest"
"$UPD" > /dev/null
[ "$(cat "$D/dpkg/version")" = "$V3" ] || no "não instalou a $V3"
ok "pula a versão revertida e instala a seguinte"

# 5) sem backup, não instala
echo "$V1" > "$D/dpkg/version"
chmod 000 "$D/data/db/morfeu.db"
if [ "$(id -u)" -ne 0 ]; then
    "$UPD" > /dev/null 2>&1 && no "instalou sem backup"
    [ "$(cat "$D/dpkg/version")" = "$V1" ] || no "instalou sem backup"
    ok "sem backup, nada instalado"
fi
chmod 600 "$D/data/db/morfeu.db"
echo "tudo certo"
