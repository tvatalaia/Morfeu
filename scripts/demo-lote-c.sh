#!/usr/bin/env bash
# Demonstração do Lote C em modo emulação — o cenário da externa:
# o kit da externa manda SRT cifrado; o decoder põe na saída SDI (emulada) e gera HLS
# para a Íris; a conexão cai e volta sozinha; uma saída de monitoração entra e sai
# com o canal no ar.
# Uso: scripts/demo-lote-c.sh   (precisa de curl, python3 e gst-launch-1.0)
# Perfis HLS pequenos: na emulação tudo é codificado em CPU (no servidor, NVENC).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q -p morfeu-api -p morfeu-worker

D=$(mktemp -d /tmp/morfeu-demo.XXXX)
head -c 32 /dev/urandom > "$D/master.key"
PORT=18091; B="http://127.0.0.1:$PORT/api/v1"; J='Content-Type: application/json'
SRT=19950; PASS="externa-sergipano-2026"
MORFEU_DB_PATH="$D/morfeu.db" MORFEU_LISTEN="127.0.0.1:$PORT" MORFEU_INSECURE_COOKIE=1 MORFEU_EMULATION=1 \
MORFEU_WORKER_BIN="$PWD/target/debug/morfeu-worker" MORFEU_RUN_DIR="$D/run" MORFEU_DATA_DIR="$D/data" \
MORFEU_MASTER_KEY_PATH="$D/master.key" MORFEU_PUBLIC_HOST=morfeu.tvatalaia.local MORFEU_LOG=warn \
./target/debug/morfeu-api > "$D/api.log" 2>&1 &
API=$!
KIT=""
trap 'kill $API $KIT 2>/dev/null; wait $API 2>/dev/null; [ -n "${KEEP:-}" ] && echo "(mantido em $D)" || rm -rf "$D"' EXIT
sleep 1.5
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
kit() {  # kit de externa de teste: barras 320x180 em H.264 + AAC, TS por SRT caller
  gst-launch-1.0 -q videotestsrc is-live=true pattern=smpte ! video/x-raw,width=320,height=180,framerate=30000/1001 \
    ! x264enc tune=zerolatency speed-preset=ultrafast bitrate=600 key-int-max=30 ! h264parse ! mux. \
    audiotestsrc is-live=true ! audioconvert ! avenc_aac ! aacparse ! mux. \
    mpegtsmux name=mux alignment=7 ! srtsink uri="srt://127.0.0.1:$SRT?mode=caller" streamid="$1" \
    passphrase="$PASS" pbkeylen=32 latency=120 wait-for-connection=false > /dev/null 2>&1 &
  KIT=$!
}
status() { curl -s -b "$D/c" "$B/channels/$ID/status"; }

curl -s -H "$J" -d '{"admin":{"username":"john","display_name":"John","password":"Correta#Cavalo9"}}' "$B/setup" > /dev/null
curl -s -c "$D/c" -H "$J" -d '{"username":"john","password":"Correta#Cavalo9"}' "$B/auth/login" > "$D/l.json"
H="X-Morfeu-CSRF: $(j "d['csrf_token']" < "$D/l.json")"

echo "1. Uma ponta SRT aberta para a internet sem passphrase é recusada:"
cat > "$D/canal.json" <<J2
{"name": "Externa", "type": "decoder",
 "input": {"kind": "srt", "srt": {"mode": "listener", "port": $SRT, "latency_ms": 120, "stream_id": "externa1"}},
 "config": {"video": {"codec": "h264", "profile": "high", "width": 1280, "height": 720, "fps": "50", "bitrate_kbps": 4000, "gop_frames": 50},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 5000}},
 "outputs": [{"name": "Switcher", "kind": "sdi", "sdi": {"sdi_port_id": "decklink:0:3", "format": "720p50"}},
             {"name": "Íris", "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 4,
              "renditions": [{"width": 640, "height": 360, "bitrate_kbps": 900}, {"width": 320, "height": 180, "bitrate_kbps": 300}]}}]}
J2
curl -s -b "$D/c" -H "$J" -H "$H" -d @"$D/canal.json" "$B/channels" | j "'   ', d['errors'][0]['field'], d['errors'][0]['code'], '—', d['errors'][0]['message']"

echo "2. Com passphrase: canal decoder 'Externa' (SRT listener → SDI 720p50 + HLS em 2 perfis)"
python3 - "$D/canal.json" "$PASS" <<'PY'
import json,sys; p=sys.argv[1]; d=json.load(open(p)); d['input']['srt']['passphrase']={'value':sys.argv[2]}; json.dump(d,open(p,'w'))
PY
curl -s -b "$D/c" -H "$J" -H "$H" -d @"$D/canal.json" "$B/channels" > "$D/ch.json"
ID=$(j "d['id']" < "$D/ch.json")
j "'   id', d['id'], '| passphrase gravada:', d['input']['srt']['passphrase']" < "$D/ch.json"

echo "3. No ar sem o kit: SDI e HLS saem com o slate, à espera da externa"
curl -s -b "$D/c" -H "$H" -X POST "$B/channels/$ID/actions/start" > /dev/null; sleep 5
status | j "'   estado:', d['state'], '| qps na saída:', round(d['metrics']['fps'],1)"

echo "4. Um kit com o Stream ID errado é recusado (e o alarme aparece)"
kit intruso; sleep 3
status | j "'   alarmes:', [(a['code'], a['message']) for a in d.get('alarms',[])]"
kill $KIT; wait $KIT 2>/dev/null || true

echo "5. O kit certo conecta: canal NO AR com formato, origem e estatísticas SRT"
T0=$(date +%s.%N); kit externa1
for _ in $(seq 1 40); do [ "$(status | j "d['state']")" = on_air ] && break; sleep 0.25; done
python3 -c "import sys; print('   entrou no ar em %.1f s' % (float(sys.argv[2])-float(sys.argv[1])))" "$T0" "$(date +%s.%N)"
sleep 3
status | j "'   formato:', d['metrics']['input_format'], '| origem:', d['metrics']['input_peer'], '| chegada:', round(d['metrics']['input_bitrate_kbps']), 'kbit/s | RTT:', round(d['metrics']['input_srt']['rtt_ms'],2), 'ms | erros CC:', d['metrics']['cc_errors']"

echo "6. HLS para a Íris (URL publicada pela API, playlist master com 2 perfis)"
curl -s -b "$D/c" "$B/channels/$ID/outputs" | j "'   ' + [o['url'] for o in d['items'] if o['kind']=='hls'][0]"
HLS=$(ls -d "$D"/data/hls/"$ID"/*/ | head -1)
grep RESOLUTION "$HLS/master.m3u8" | sed 's/^/   /'
sleep 4
python3 - "$HLS" <<'PY'
import sys,os
d=sys.argv[1]
r=[ [l for l in open(os.path.join(d,f"r{i}/index.m3u8")) if l.startswith('#EXTINF')] for i in (0,1)]
print('   segmentos r0:', len(r[0]), '| r1:', len(r[1]), '| cortes alinhados:', r[0]==r[1])
PY

echo "7. O link da externa cai: SEM ENTRADA com slate, e volta sozinho quando o kit reconecta"
kill $KIT; wait $KIT 2>/dev/null || true; sleep 3
status | j "'   estado:', d['state'], '| qps na saída:', round(d['metrics']['fps'],1)"
kit externa1
for _ in $(seq 1 40); do [ "$(status | j "d['state']")" = on_air ] && break; sleep 0.25; done
status | j "'   estado:', d['state']"

echo "8. Uma saída HLS de monitoração entra a quente (sem reiniciar o canal) e sai"
PID0=$(status | j "d['pid']")
curl -s -b "$D/c" -H "$J" -H "$H" -d "{\"name\":\"Monitor\",\"kind\":\"hls\",\"hls\":{\"segment_s\":2,\"playlist_size\":3,\"renditions\":[{\"width\":320,\"height\":180,\"bitrate_kbps\":300}]}}" \
  "$B/channels/$ID/outputs" > "$D/o.json"
j "'   URL:', d['url']" < "$D/o.json"; OID=$(j "d['id']" < "$D/o.json"); sleep 2
V=$(curl -s -b "$D/c" "$B/channels/$ID" | j "d['version']")
curl -s -b "$D/c" "$B/channels/$ID" | j "'   saídas:', [o['name'] for o in d['outputs']], '| reinício necessário:', d['restart_required']"
curl -s -o /dev/null -w "   remoção: HTTP %{http_code}\n" -b "$D/c" -H "$H" -H "If-Match: \"$V\"" -X DELETE "$B/channels/$ID/outputs/$OID"
status | j "'   mesmo worker (pid ' + str(d['pid']) + '):', d['pid'] == $PID0"

echo "9. Log de eventos do canal (últimos 20)"
curl -s -b "$D/c" "$B/channels/$ID/events?limit=20" | j "'\n'.join('   %s %-22s %s' % (i['at'][11:19], i['type'], {k:v for k,v in i['data'].items() if v is not None}) for i in reversed(d['items']))"

curl -s -b "$D/c" -H "$J" -H "$H" -d '{"confirm_name":"Externa"}' "$B/channels/$ID/actions/stop" > /dev/null
echo "10. Ao parar, as playlists HLS ganham ENDLIST:"
grep -l ENDLIST "$HLS"/r*/index.m3u8 | sed "s|$HLS|   |"
