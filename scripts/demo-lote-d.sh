#!/usr/bin/env bash
# Demonstração do Lote D em modo emulação — o canal do programa com intervalo comercial:
# SCTE-35 pela API (com IDR no corte e marcas no HLS), closed caption no TS e em WebVTT,
# alarme de legenda ausente, saída cifrada em BISS-1 que o TSDuck decifra, chave revelada
# com auditoria e duas faixas de áudio (AAC-LC e HE-AAC v2).
# Uso: scripts/demo-lote-d.sh   (precisa de curl, python3, ffmpeg/ffprobe; tsp opcional)
# O HE-AAC precisa do plugin fdkaac do pacote (packaging/fdkaac/build.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q -p morfeu-api -p morfeu-worker

D=$(mktemp -d /tmp/morfeu-demo.XXXX)
head -c 32 /dev/urandom > "$D/master.key"
PORT=18092; B="http://127.0.0.1:$PORT/api/v1"; J='Content-Type: application/json'
UDP=19960; KEY="0123456789ab"
MORFEU_DB_PATH="$D/morfeu.db" MORFEU_LISTEN="127.0.0.1:$PORT" MORFEU_INSECURE_COOKIE=1 MORFEU_EMULATION=1 \
MORFEU_WORKER_BIN="$PWD/target/debug/morfeu-worker" MORFEU_RUN_DIR="$D/run" MORFEU_DATA_DIR="$D/data" \
MORFEU_MASTER_KEY_PATH="$D/master.key" MORFEU_PUBLIC_HOST=morfeu.tvatalaia.local MORFEU_LOG=warn \
./target/debug/morfeu-api > "$D/api.log" 2>&1 &
API=$!
trap 'kill $API 2>/dev/null; wait $API 2>/dev/null; [ -n "${KEEP:-}" ] && echo "(mantido em $D)" || rm -rf "$D"' EXIT
sleep 1.5
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
status() { curl -s -b "$D/c" "$B/channels/$ID/status"; }
capture() {  # grava $2 segundos do UDP em $1
  python3 - "$1" "$2" "$UDP" <<'PY'
import socket,sys,time
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); s.bind(("127.0.0.1",int(sys.argv[3]))); s.settimeout(0.2)
end=time.time()+float(sys.argv[2]); out=open(sys.argv[1],"wb")
while time.time()<end:
    try: out.write(s.recv(65536))
    except socket.timeout: pass
PY
}
worker() {  # comando direto ao worker (só emulação): liga ou desliga a legenda de teste
  python3 - "$D/run/$ID/ctl.sock" "$1" <<'PY'
import socket,sys,json
s=socket.socket(socket.AF_UNIX); s.settimeout(3); s.connect(sys.argv[1])
s.sendall((json.dumps({"v":1,"id":"demo","type":"emulate_captions","present":sys.argv[2]=="on"})+"\n").encode())
buf=b""
while b'"demo"' not in buf:  # espera a resposta do comando antes de fechar
    chunk=s.recv(65536)
    if not chunk: break
    buf+=chunk
PY
}

curl -s -H "$J" -d '{"admin":{"username":"john","display_name":"John","password":"Correta#Cavalo9"}}' "$B/setup" > /dev/null
curl -s -c "$D/c" -H "$J" -d '{"username":"john","password":"Correta#Cavalo9"}' "$B/auth/login" > "$D/l.json"
H="X-Morfeu-CSRF: $(j "d['csrf_token']" < "$D/l.json")"

echo "1. Canal 'Programa': SCTE-35 no PID 500, legenda repassada + WebVTT, áudio AAC-LC e HE-AAC v2,"
echo "   saída UDP cifrada em BISS-1 e HLS para a Íris"
cat > "$D/canal.json" <<J2
{"name": "Programa", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
 "config": {"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001", "bitrate_kbps": 1500, "gop_frames": 30},
            "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258},
                      {"pairs": [2], "codec": "he_aac_v2", "bitrate_kbps": 48, "lang": "eng", "pid": 259}],
            "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "scte35_pid": 500, "mux_rate_kbps": 2500},
            "scte": {"manual": true, "auto_return": true},
            "captions": {"passthrough_608_708": true, "webvtt": true, "absence_alarm_s": 5}},
 "outputs": [{"name": "Mux da emissora", "kind": "udp", "udp": {"address": "127.0.0.1", "port": $UDP},
              "biss": {"mode": "1", "key": {"value": "$KEY"}}},
             {"name": "Íris", "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 10,
              "renditions": [{"width": 640, "height": 360, "bitrate_kbps": 800}]}}]}
J2
curl -s -b "$D/c" -H "$J" -H "$H" -d @"$D/canal.json" "$B/channels" > "$D/ch.json"
ID=$(j "d['id']" < "$D/ch.json")
j "'   chave BISS gravada:', [o for o in d['outputs'] if o['kind']=='udp'][0]['biss']['key']" < "$D/ch.json"
OUT=$(j "[o for o in d['outputs'] if o['kind']=='udp'][0]['id']" < "$D/ch.json")

curl -s -b "$D/c" -H "$H" -X POST "$B/channels/$ID/actions/start" > /dev/null
for _ in $(seq 1 40); do [ "$(status | j "d['state']")" = on_air ] && break; sleep 0.25; done
sleep 3
echo "2. No ar: legenda presente e nenhum alarme"
status | j "'   estado:', d['state'], '| legenda:', d['metrics']['captions_present'], '| alarmes:', [a['code'] for a in d.get('alarms',[])]"

echo "3. O TS cifrado: sem a chave, ninguém vê; com a chave, o TSDuck decifra"
capture "$D/cifrado.ts" 5
python3 - "$D/cifrado.ts" <<'PY'
import sys
d=open(sys.argv[1],"rb").read(); n=c=0
for i in range(0,len(d)-187,188):
    p=d[i:i+188]; pid=((p[1]&0x1f)<<8)|p[2]
    if pid in (257,258,259) and p[3]&0x10: n+=1; c+=(p[3]>>6)!=0
print("   pacotes de áudio e vídeo cifrados: %d de %d" % (c,n))
PY
if command -v tsp > /dev/null; then
  CW=$(python3 -c "k=bytes.fromhex('$KEY'); print((k[:3]+bytes([sum(k[:3])&255])+k[3:]+bytes([sum(k[3:])&255])).hex().upper())")
  tsp -I file "$D/cifrado.ts" -P descrambler --cw "$CW" --pid 257 --pid 258 --pid 259 -O file "$D/claro.ts"
else
  echo "   (tsp ausente: TSDuck não instalado; a verificação segue no TS cifrado)"; cp "$D/cifrado.ts" "$D/claro.ts"
fi
echo "4. Áudio no TS decifrado (perfis lidos pelo ffprobe):"
ffprobe -v quiet -select_streams a -show_entries stream=codec_name,profile,sample_rate,channels -of csv=p=0 "$D/claro.ts" 2>/dev/null \
  | awk 'NF && !seen[$0]++' | sed 's/^/   /'
echo "5. Legenda no TS (SEI A/53 lido pelo ffmpeg):"
ffmpeg -v error -f lavfi -i "movie=$D/claro.ts[out0+subcc]" -map 0:s -f srt - 2>/dev/null | grep MORFEU | tail -2 | sed 's/^/   /'

echo "6. Revelar a chave BISS: só administrador e engenharia, e fica na auditoria"
curl -s -b "$D/c" -H "$H" -X POST "$B/channels/$ID/secrets/output:$OUT.biss.key/actions/reveal" | j "'   valor:', d['value']"
curl -s -b "$D/c" "$B/audit?limit=1" | j "'   auditoria:', d['items'][0]['action'], d['items'][0]['after']"

echo "7. Break comercial de 6 s pela API: a automação repete o pedido e o operador dá duplo clique"
splice() {  # $1 rótulo, $2 Idempotency-Key (ou vazio)
  curl -s -b "$D/c" -H "$J" -H "$H" ${2:+-H "Idempotency-Key: $2"} -w "\n%{http_code}" \
    -d '{"type":"out","duration_ms":6000,"event_id":42,"preroll_ms":1000}' "$B/channels/$ID/splices" \
    | python3 -c "import sys,json; b,c=sys.stdin.read().rsplit(chr(10),1); d=json.loads(b); print('   $1: HTTP', c, '| evento', d['break']['event_id'], '| PTS', d['break']['pts'], '| criado agora:', d['created'])"
}
splice "automação          " "playout-42"
splice "automação de novo  " "playout-42"
splice "duplo clique (sem chave)" ""
curl -s -b "$D/c" "$B/channels/$ID/splices/current" | j "'   break em andamento:', d['break'] is not None"
HLS=$(ls -d "$D"/data/hls/"$ID"/*/ | head -1)
for _ in $(seq 1 60); do grep -q CUE-IN "$HLS/r0/index.m3u8" 2>/dev/null && break; sleep 0.5; done
echo "   playlist do HLS em volta do corte:"
grep -B1 -A2 "CUE-" "$HLS/r0/index.m3u8" | sed 's/^/     /'
curl -s -b "$D/c" "$B/channels/$ID/splices/current" | j "'   depois da volta automática, break em andamento:', d['break'] is not None"

echo "8. Legendas WebVTT para a Íris"
grep SUBTITLES "$HLS/master.m3u8" | sed 's/^/   /'
V=$(grep '\.vtt' "$HLS/subs/index.m3u8" | tail -2 | head -1)
sed 's/^/     /' "$HLS/subs/$V" | head -8

echo "9. A legenda some do sinal ao vivo: CC_AUSENTE em 5 s; volta e o alarme fecha"
worker off; sleep 7
status | j "'   legenda:', d['metrics']['captions_present'], '| alarmes:', [(a['code'], a['message']) for a in d.get('alarms',[])]"
worker on; sleep 3
status | j "'   legenda:', d['metrics']['captions_present'], '| alarmes:', [a['code'] for a in d.get('alarms',[])]"

echo "10. Log de eventos do canal"
curl -s -b "$D/c" "$B/channels/$ID/events?limit=20" | j "'\n'.join('   %s %-14s %s' % (i['at'][11:19], i['type'], {k:v for k,v in i['data'].items() if v is not None}) for i in reversed(d['items']))"

curl -s -b "$D/c" -H "$J" -H "$H" -d '{"confirm_name":"Programa"}' "$B/channels/$ID/actions/stop" > /dev/null
echo "11. Ao parar, vídeo e legendas ganham ENDLIST:"
grep -l ENDLIST "$HLS"/r0/index.m3u8 "$HLS"/subs/index.m3u8 | sed "s|$HLS|   |"
