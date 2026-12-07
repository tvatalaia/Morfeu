#!/usr/bin/env bash
# Demonstração do Lote B em modo emulação: login, canal pela API, no ar em UDP,
# queda do worker com retorno automático e auditoria.
# Uso: scripts/demo-lote-b.sh   (precisa de curl e python3; compila em modo debug)
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q -p morfeu-api -p morfeu-worker

D=$(mktemp -d /tmp/morfeu-demo.XXXX)
head -c 32 /dev/urandom > "$D/master.key"
PORT=18090; B="http://127.0.0.1:$PORT/api/v1"; J='Content-Type: application/json'
MORFEU_DB_PATH="$D/morfeu.db" MORFEU_LISTEN="127.0.0.1:$PORT" MORFEU_INSECURE_COOKIE=1 MORFEU_EMULATION=1 \
MORFEU_WORKER_BIN="$PWD/target/debug/morfeu-worker" MORFEU_RUN_DIR="$D/run" MORFEU_DATA_DIR="$D/data" \
MORFEU_MASTER_KEY_PATH="$D/master.key" MORFEU_LOG=warn ./target/debug/morfeu-api > "$D/api.log" 2>&1 &
API=$!
trap 'kill $API 2>/dev/null; wait $API 2>/dev/null; rm -rf "$D"' EXIT
sleep 1.5
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }

echo "1. Antes da configuração inicial, a API só aceita o assistente:"
curl -s "$B/channels" | j "'   ', d['code']"

echo "2. Assistente: cria o administrador"
curl -s -H "$J" -d '{"admin":{"username":"john","display_name":"John","password":"Correta#Cavalo9"}}' "$B/setup" | j "'   ', d['user']['username'], d['user']['role']"

echo "3. Login"
curl -s -c "$D/c" -H "$J" -d '{"username":"john","password":"Correta#Cavalo9"}' "$B/auth/login" > "$D/l.json"
CSRF=$(j "d['csrf_token']" < "$D/l.json"); H="X-Morfeu-CSRF: $CSRF"
echo "   sessão aberta, permissões: $(j "len(d['permissions'])" < "$D/l.json")"

echo "4. Cria o canal 'Programa' (encoder SDI → H.264/AAC → TS 2 Mbit/s em UDP)"
cat > "$D/canal.json" <<'J2'
{"name": "Programa", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
 "config": {"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001", "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
 "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 15999}}]}
J2
ID=$(curl -s -b "$D/c" -H "$J" -H "$H" -d @"$D/canal.json" "$B/channels" | j "d['id']")
echo "   id $ID"

echo "5. Um segundo canal na mesma porta SDI é recusado:"
sed 's/"Programa"/"Outro"/' "$D/canal.json" | curl -s -b "$D/c" -H "$J" -H "$H" -d @- "$B/channels" | j "'   ', d['code'], '—', d['detail']"

echo "6. Põe no ar"
curl -s -b "$D/c" -H "$H" -X POST "$B/channels/$ID/actions/start" > /dev/null
sleep 4
curl -s -b "$D/c" "$B/channels/$ID/status" > "$D/s.json"
PID=$(j "d['pid']" < "$D/s.json")
j "'   estado:', d['state'], '| qps:', round(d['metrics']['fps'],1), '| saída:', round(sum(o['bitrate_kbps'] for o in d['metrics']['outputs'].values())), 'kbit/s | worker pid', d['pid']" < "$D/s.json"

echo "7. Derruba o worker de propósito (kill -9 $PID) e espera o retorno automático"
kill -9 "$PID"; sleep 3
curl -s -b "$D/c" "$B/channels/$ID/status" | j "'   estado:', d['state'], '| reinícios:', d['restarts'], '| novo pid:', d['pid']"

echo "8. Parar sem confirmar o nome é recusado; com o nome, para"
curl -s -b "$D/c" -H "$H" -X POST "$B/channels/$ID/actions/stop" | j "'   ', d['errors'][0]['code']"
curl -s -b "$D/c" -H "$J" -H "$H" -d '{"confirm_name":"Programa"}' "$B/channels/$ID/actions/stop" | j "'   estado:', d['state']"

echo "9. Auditoria (íntegra) com as ações registradas"
curl -s -b "$D/c" "$B/audit/verify" | j "'   cadeia íntegra:', d['ok'], '| registros:', d['checked']"
curl -s -b "$D/c" "$B/audit?limit=20" | j "'   ' + ' → '.join(i['action'] for i in reversed(d['items']))"
