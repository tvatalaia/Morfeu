#!/usr/bin/env bash
# Teste da cópia de segurança e da restauração (T15.6), em emulação e sem root:
# cria dois canais, faz a cópia com a API no ar, apaga um canal, restaura a cópia e
# confere que a API volta com os dois canais e com o segredo (BISS) ainda legível.
# Uso: scripts/test-backup-restore.sh   (precisa de curl, python3 e sqlite3)
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q -p morfeu-api -p morfeu-worker

D=$(mktemp -d /tmp/morfeu-backup.XXXX)
head -c 32 /dev/urandom > "$D/master.key"
PORT=18094; B="http://127.0.0.1:$PORT/api/v1"; J='Content-Type: application/json'
cat > "$D/morfeu.env" <<ENV
MORFEU_DB_PATH=$D/db/morfeu.db
MORFEU_DATA_DIR=$D
MORFEU_BACKUP_KEEP=2
MORFEU_BACKUP_COPY_DIR=$D/rede
ENV
mkdir -p "$D/db" "$D/rede"
export MORFEU_ENV_FILE="$D/morfeu.env" MORFEU_DB_OWNER=""
api() {
    MORFEU_DB_PATH="$D/db/morfeu.db" MORFEU_LISTEN="127.0.0.1:$PORT" MORFEU_INSECURE_COOKIE=1 MORFEU_EMULATION=1 \
    MORFEU_WORKER_BIN="$PWD/target/debug/morfeu-worker" MORFEU_RUN_DIR="$D/run" MORFEU_DATA_DIR="$D" \
    MORFEU_MASTER_KEY_PATH="$D/master.key" MORFEU_LOG=warn ./target/debug/morfeu-api >> "$D/api.log" 2>&1 &
    API=$!
    for _ in $(seq 1 40); do curl -sf "http://127.0.0.1:$PORT/healthz" > /dev/null && return; sleep 0.25; done
    echo "API não subiu"; exit 1
}
trap 'kill ${API:-0} 2>/dev/null; wait 2>/dev/null; [ -n "${KEEP:-}" ] && echo "(mantido em $D)" || rm -rf "$D"' EXIT
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
login() {
    curl -s -c "$D/c" -H "$J" -d '{"username":"john","password":"Correta#Cavalo9"}' "$B/auth/login" > "$D/l.json"
    H="X-Morfeu-CSRF: $(j "d['csrf_token']" < "$D/l.json")"
}
canal() {
    curl -s -b "$D/c" -H "$J" -H "$H" -d "{\"name\": \"$1\", \"type\": \"encoder\",
      \"input\": {\"kind\": \"sdi\", \"sdi_port_id\": \"decklink:0:$2\"},
      \"config\": {\"video\": {\"codec\": \"h264\", \"profile\": \"high\", \"width\": 640, \"height\": 360,
                  \"fps\": \"30000/1001\", \"bitrate_kbps\": 1500, \"gop_frames\": 30},
                  \"audio\": [{\"pairs\": [1], \"codec\": \"aac_lc\", \"bitrate_kbps\": 128, \"lang\": \"por\", \"pid\": 258}],
                  \"ts\": {\"service_id\": 1, \"pmt_pid\": 256, \"pcr_pid\": 257, \"video_pid\": 257, \"mux_rate_kbps\": 2500}},
      \"outputs\": [{\"name\": \"Mux\", \"kind\": \"udp\", \"udp\": {\"address\": \"127.0.0.1\", \"port\": 1997$2},
                    \"biss\": {\"mode\": \"1\", \"key\": {\"value\": \"0123456789ab\"}}}]}" "$B/channels" | j "d['id']"
}
nomes() { curl -s -b "$D/c" "$B/channels" | j "sorted(c['name'] for c in d['items'])"; }

api
curl -s -H "$J" -d '{"admin":{"username":"john","display_name":"John","password":"Correta#Cavalo9"}}' "$B/setup" > /dev/null
login
A=$(canal "Atalaia HD" 0); canal "Atalaia Notícias" 1 > /dev/null
echo "1. Dois canais: $(nomes)"

echo "2. Cópia com a API no ar (três vezes: ficam só as 2 mais novas, aqui e na pasta de rede)"
for _ in 1 2 3; do packaging/bin/morfeuctl backup > "$D/backup.out"; sleep 1.1; done
cat "$D/backup.out" | sed 's/^/   /'
[ "$(find "$D/backup" -name '*.db.gz' | wc -l)" -eq 2 ] || { echo "FALHA: retenção local"; exit 1; }
[ "$(find "$D/rede" -name '*.db.gz' | wc -l)" -eq 2 ] || { echo "FALHA: retenção na rede"; exit 1; }
COPIA=$(find "$D/backup" -name '*.db.gz' | sort | tail -1)

echo "3. Apaga o canal Atalaia HD"
curl -s -b "$D/c" -H "$H" -H "If-Match: \"1\"" -X DELETE "$B/channels/$A" -o /dev/null -w "   DELETE: %{http_code}\n"
echo "   canais: $(nomes)"

echo "4. Para a API e restaura a cópia"
kill "$API"; wait "$API" 2> /dev/null || true
packaging/bin/morfeuctl restaurar "$COPIA" | sed 's/^/   /'

echo "5. A API volta com os dois canais e a chave BISS ainda abre"
api; login
echo "   canais: $(nomes)"
[ "$(nomes)" = "['Atalaia HD', 'Atalaia Notícias']" ] || { echo "FALHA: canal não voltou"; exit 1; }
curl -s -b "$D/c" "$B/channels/$A" | j "'   chave BISS gravada:', d['outputs'][0]['biss']['key']"
curl -s -b "$D/c" -H "$H" -X POST "$B/channels/$A/actions/start" -o /dev/null -w "   pôr no ar: %{http_code}\n"
for _ in $(seq 1 40); do
    S=$(curl -s -b "$D/c" "$B/channels/$A/status" | j "d['state']"); [ "$S" = on_air ] && break; sleep 0.25
done
echo "   estado: $S"
[ "$S" = on_air ] || { echo "FALHA: o canal restaurado não entrou no ar (segredo ilegível?)"; exit 1; }

echo "6. Um arquivo que não é banco do Morfeu é recusado"
echo "lixo" | gzip > "$D/lixo.db.gz"
if packaging/bin/morfeuctl restaurar "$D/lixo.db.gz" 2> "$D/err"; then echo "FALHA: aceitou lixo"; exit 1; fi
sed 's/^/   /' "$D/err"
echo "OK: cópia e restauração conferidas"
