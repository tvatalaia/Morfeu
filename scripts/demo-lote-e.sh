#!/usr/bin/env bash
# Demonstração do Lote E em modo emulação: alarmes com persistência e notificação por
# webhook assinado e trap SNMP v2c, Prometheus, presets, exportação e importação, MPTS
# com remapeamento e canal transcoder. A cópia de segurança tem o próprio roteiro
# (scripts/test-backup-restore.sh) e o pacote .deb está em docs/04-qa/DEMO_LOTE_E.md.
# Uso: scripts/demo-lote-e.sh   (precisa de curl, python3 e ffprobe; snmptrapd opcional)
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build -q -p morfeu-api -p morfeu-worker

D=$(mktemp -d /tmp/morfeu-demo-e.XXXX)
head -c 32 /dev/urandom > "$D/master.key"
PORT=18095; B="http://127.0.0.1:$PORT/api/v1"; J='Content-Type: application/json'
HOOK=19990; TRAP=19162; MPTS=19991; TRANS=19992
SECRET="assinatura-do-webhook-2026"
PIDS=()
trap 'kill ${PIDS[*]} 2>/dev/null; wait 2>/dev/null; [ -n "${KEEP:-}" ] && echo "(mantido em $D)" || rm -rf "$D"' EXIT

# receptor do webhook: responde 500 às duas primeiras tentativas de cada entrega
python3 - "$HOOK" "$D/hook.log" <<'PY' &
import http.server, sys, json
port, log = int(sys.argv[1]), sys.argv[2]
tries = {}
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        dl = self.headers.get("X-Morfeu-Delivery")
        tries[dl] = tries.get(dl, 0) + 1
        ok = tries[dl] > 2
        with open(log, "a") as f:
            f.write(json.dumps({"try": tries[dl], "ok": ok, "sig": self.headers.get("X-Morfeu-Signature"),
                                "delivery": dl, "body": body.decode()}) + "\n")
        self.send_response(200 if ok else 500); self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
PY
PIDS+=($!)
if command -v snmptrapd > /dev/null; then
    echo "authCommunity log atalaia-ro" > "$D/snmptrapd.conf"
    SNMP_PERSISTENT_DIR="$D" MIBS="" snmptrapd -f -C -n -On -Lf "$D/traps.log" -c "$D/snmptrapd.conf" "udp:127.0.0.1:$TRAP" &
    PIDS+=($!)
fi

MORFEU_DB_PATH="$D/morfeu.db" MORFEU_LISTEN="127.0.0.1:$PORT" MORFEU_INSECURE_COOKIE=1 MORFEU_EMULATION=1 \
MORFEU_WORKER_BIN="$PWD/target/debug/morfeu-worker" MORFEU_RUN_DIR="$D/run" MORFEU_DATA_DIR="$D/data" \
MORFEU_MASTER_KEY_PATH="$D/master.key" MORFEU_METRICS_ALLOW=127.0.0.1 MORFEU_LOG=warn \
./target/debug/morfeu-api > "$D/api.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 1 40); do curl -sf "http://127.0.0.1:$PORT/healthz" > /dev/null && break; sleep 0.25; done
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
post() { curl -s -b "$D/c" -H "$J" -H "$H" -d "$2" "$B/$1"; }
curl -s -H "$J" -d '{"admin":{"username":"john","display_name":"John","password":"Correta#Cavalo9"}}' "$B/setup" > /dev/null
curl -s -c "$D/c" -H "$J" -d '{"username":"john","password":"Correta#Cavalo9"}' "$B/auth/login" > "$D/l.json"
H="X-Morfeu-CSRF: $(j "d['csrf_token']" < "$D/l.json")"
worker() {  # liga ou desliga a legenda de teste do canal $1 (só emulação)
    python3 - "$D/run/$1/ctl.sock" "$2" <<'PY'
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
wait_on_air() { for _ in $(seq 1 60); do [ "$(curl -s -b "$D/c" "$B/channels/$1/status" | j "d['state']")" = on_air ] && return; sleep 0.25; done; }
capture() {  # grava $2 segundos do UDP $3 em $1
    python3 - "$1" "$2" "$3" <<'PY'
import socket,sys,time
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); s.bind(("127.0.0.1",int(sys.argv[3]))); s.settimeout(0.2)
end=time.time()+float(sys.argv[2]); out=open(sys.argv[1],"wb")
while time.time()<end:
    try: out.write(s.recv(65536))
    except socket.timeout: pass
PY
}
V='"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001", "bitrate_kbps": 1200, "gop_frames": 30}'
A='"audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}]'
TS='"ts": {"service_id": 1, "service_name": "Atalaia", "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}'

echo "1. Destinos de notificação: webhook assinado (o receptor falha 2 vezes de propósito) e trap SNMP v2c"
post notification-targets "{\"kind\":\"webhook\",\"name\":\"Plantão técnico\",\"config\":{\"url\":\"http://127.0.0.1:$HOOK/morfeu\"},
  \"secret\":\"$SECRET\",\"min_severity\":\"warning\"}" | j "'   ', d['name'], '| segredo:', d['secret']"
post notification-targets "{\"kind\":\"snmp_v2c\",\"name\":\"NMS\",\"config\":{\"host\":\"127.0.0.1\",\"port\":$TRAP},
  \"secret\":\"atalaia-ro\",\"min_severity\":\"warning\"}" | j "'   ', d['name'], '| community:', d['secret']"

echo "2. Regra do CC_AUSENTE: abre depois de 3 s sem legenda e só fecha com 2 s de legenda de volta"
curl -s -b "$D/c" -H "$J" -H "$H" -X PATCH -d '{"persistence_ms":3000,"clear_persistence_ms":2000,"severity":"major"}' \
    "$B/alarm-definitions/CC_AUSENTE" | j "'   ', d['code'], d['severity'], d['persistence_ms'], 'ms /', d['clear_persistence_ms'], 'ms'"

echo "3. Canal 'Programa' no ar, com legenda e saída para o MPTS"
ID=$(post channels "{\"name\":\"Programa\",\"type\":\"encoder\",\"input\":{\"kind\":\"sdi\",\"sdi_port_id\":\"decklink:0:0\"},
  \"config\":{$V,$A,$TS,\"captions\":{\"passthrough_608_708\":true,\"absence_alarm_s\":1}},
  \"outputs\":[{\"name\":\"Retorno\",\"kind\":\"udp\",\"udp\":{\"address\":\"127.0.0.1\",\"port\":19993}}]}" | j "d['id']")
post "channels/$ID/actions/start" '{}' > /dev/null; wait_on_air "$ID"; sleep 2

echo "4. A legenda some por 1 s e volta: nada abre (persistência)"
worker "$ID" off; sleep 1; worker "$ID" on; sleep 4
curl -s -b "$D/c" "$B/alarms/active" | j "'   alarmes abertos do canal:', [a['code'] for a in d['items'] if a['channel_id']]"

echo "5. A legenda some de verdade: CC_AUSENTE abre, vai para o painel, o webhook e o NMS"
worker "$ID" off; sleep 7
curl -s -b "$D/c" "$B/alarms/active" | j "'\n'.join('   %s %s — %s' % (a['severity'], a['code'], a['message']) for a in d['items'] if a['channel_id'])"
ALARM=$(curl -s -b "$D/c" "$B/alarms/active" | j "[a['id'] for a in d['items'] if a['code']=='CC_AUSENTE'][0]")
echo "   o operador marca como visto:"
post "alarms/$ALARM/actions/ack" '{}' | j "'   visto por', d['acked_by']"
worker "$ID" on
for _ in $(seq 1 40); do
    [ "$(curl -s -b "$D/c" "$B/alarms/active" | j "len([a for a in d['items'] if a['code']=='CC_AUSENTE'])")" = 0 ] && break; sleep 0.5
done
curl -s -b "$D/c" "$B/alarms/history?code=CC_AUSENTE" | j "'\n'.join('   histórico: abriu %s, fechou %s, durou %.0f s, visto por %s' % (a['opened_at'][11:19], (a['cleared_at'] or '-')[11:19], a['duration_s'] or 0, a['acked_by']) for a in d['items'])"

echo "6. Webhook do CC_AUSENTE: falha, nova tentativa em 10 s, falha, nova em 60 s, entregue"
for _ in $(seq 1 90); do
    python3 -c "import json,sys; sys.exit(0 if any(json.loads(l)['ok'] and 'CC_AUSENTE' in l for l in open('$D/hook.log')) else 1)" 2>/dev/null && break
    sleep 1
done
python3 - "$D/hook.log" "$SECRET" <<'PY'
import json,sys,hmac,hashlib,datetime
for l in open(sys.argv[1]):
    e=json.loads(l); b=json.loads(e["body"])
    if b["alarm"]["code"]!="CC_AUSENTE" or b["event"]!="alarm.opened": continue
    good=e["sig"]=="sha256="+hmac.new(sys.argv[2].encode(),e["body"].encode(),hashlib.sha256).hexdigest()
    print("   tentativa %d: %s | entrega %s | assinatura %s | %s" % (e["try"], b["event"], e["delivery"][-8:],
          "confere" if good else "NÃO confere", "aceita" if e["ok"] else "receptor respondeu 500"))
PY
if [ -f "$D/traps.log" ]; then
    echo "   traps do CC_AUSENTE recebidos pelo snmptrapd:"
    python3 - "$D/traps.log" <<'PY'
import re,sys
names={"1":"morfeuAlarmOpened ","2":"morfeuAlarmCleared"}
for line in open(sys.argv[1], errors="replace"):
    if '"CC_AUSENTE"' not in line: continue
    kind=re.search(r"OID: \.1\.3\.6\.1\.4\.1\.8072\.9999\.9999\.2026\.0\.(\d)", line)
    sev=re.search(r"2026\.1\.3 = INTEGER: (\d)", line)
    print("     %s  código CC_AUSENTE, severidade %s" % (names.get(kind.group(1),"?") if kind else "?", sev.group(1) if sev else "?"))
PY

fi

echo "7. Prometheus: /metrics para o IP liberado (o X-Real-IP é o que o nginx manda)"
curl -s -H "X-Real-IP: 127.0.0.1" "http://127.0.0.1:$PORT/metrics" | grep -E "^morfeu_(channel_state|alarms_active|system_cpu)" | head -5 | sed 's/^/   /'

echo "8. Preset a partir do canal e um canal novo com ele (só nome, entrada e destino)"
P=$(post "channels/$ID/actions/save-as-preset" '{"name":"SD para retorno"}' | j "d['id']")
ID2=$(post channels "{\"preset_id\":\"$P\",\"name\":\"Notícias\",\"input\":{\"kind\":\"sdi\",\"sdi_port_id\":\"decklink:0:1\"},
  \"outputs\":[{\"name\":\"Retorno\",\"kind\":\"udp\",\"udp\":{\"address\":\"127.0.0.1\",\"port\":19994}}]}" | j "d['id']")
curl -s -b "$D/c" "$B/channels/$ID2" | j "'   Notícias:', d['config']['video']['width'], 'x', d['config']['video']['height'], d['config']['video']['bitrate_kbps'], 'kbit/s (do preset)'"
post "channels/$ID2/actions/start" '{}' > /dev/null; wait_on_air "$ID2"

echo "9. Exportar e importar: a simulação mostra o que entra, sem gravar"
curl -s -b "$D/c" "$B/config/export" > "$D/export.json"
j "'   exportados: %d canais, %d presets; segredos no arquivo: %s' % (len(d['channels']), len(d['presets']), 'atalaia-ro' in json.dumps(d))" < "$D/export.json"
echo "   no arquivo, o canal 'Notícias' vira 'Notícias 2' (para a simulação ter o que criar):"
python3 - "$D/export.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1]))
for c in d["channels"]:
    if c["name"]=="Notícias": c["name"]="Notícias 2"; c["input"]["sdi_port_id"]="decklink:0:2"; c["outputs"][0]["udp"]["port"]=19995
json.dump(d,open(sys.argv[1],"w"))
PY
curl -s -b "$D/c" -H "$J" -H "$H" -d @"$D/export.json" "$B/config/import?dry_run=true" \
    | j "'\n'.join('   %-7s %-8s %s' % (i['action'], i['type'], i['name']) for i in d['items'])"

echo "10. MPTS com os dois canais: os PIDs repetem, o servidor propõe o remapeamento"
MBODY="{\"name\":\"Modulador\",\"tsid\":100,\"mux_rate_kbps\":5000,\"output\":{\"address\":\"127.0.0.1\",\"port\":$MPTS},
  \"members\":[{\"channel_id\":\"$ID\"},{\"channel_id\":\"$ID2\"}]"
post muxes "$MBODY}" | j "'   %s: %s' % (d['code'], [(p['channel'], 'service_id', p['service_id'], 'PIDs +%d' % p['pid_offset']) for p in d['proposal']])"
MUX=$(post muxes "$MBODY,\"accept_remap\":true}" | j "d['id']")
post "muxes/$MUX/actions/start" '{}' > /dev/null; sleep 4
capture "$D/mpts.ts" 3 "$MPTS"
python3 - "$D/mpts.ts" <<'PY'
import sys
d=open(sys.argv[1],"rb").read(); pids={}; pat=None
for i in range(0,len(d)-187,188):
    p=d[i:i+188]; pid=((p[1]&0x1f)<<8)|p[2]; pids[pid]=pids.get(pid,0)+1
    if pid==0 and p[1]&0x40:
        s=p[5:]; n=((s[1]&0x0f)<<8|s[2])-9; pat=[(s[8+k]<<8|s[9+k], ((s[10+k]&0x1f)<<8)|s[11+k]) for k in range(0,n,4)]
dur=3.0; kbps=len(d)*8/dur/1000
print("   PAT: serviços %s" % [("service_id %d" % s, "PMT %d" % p) for s,p in pat if s])
print("   PIDs com dados: %s" % sorted(p for p in pids if p not in (0,0x1fff)))
print("   taxa: %.0f kbit/s (configurado 5000, completa com nulos: %d pacotes)" % (kbps, pids.get(0x1fff,0)))
PY
curl -s -b "$D/c" "$B/muxes/$MUX" | j "'   painel: %s, %.0f kbit/s, membros recebendo: %s' % (d['status']['state'], d['status']['stats']['out_kbps'], [m['receiving'] for m in d['status']['stats']['members']])"

echo "11. Transcoder: recebe o Retorno do Programa (640x360) por UDP e entrega em 480x270 a 600 kbit/s"
echo "   (para o MPTS e o canal Notícias antes: este ambiente tem 2 núcleos e o servidor recusa o que não cabe)"
curl -s -b "$D/c" -H "$H" -X POST "$B/muxes/$MUX/actions/stop" > /dev/null
post "channels/$ID2/actions/stop" '{"confirm_name":"Notícias"}' > /dev/null
post channels "{\"name\":\"Retorno Web\",\"type\":\"transcoder\",\"input\":{\"kind\":\"udp\",\"udp\":{\"address\":\"127.0.0.1\",\"port\":19993}},
  \"config\":{\"video\":{\"codec\":\"h264\",\"profile\":\"main\",\"width\":480,\"height\":270,\"fps\":\"30000/1001\",\"bitrate_kbps\":600,\"gop_frames\":30,\"deinterlace\":\"none\"},
  $A,$TS},\"outputs\":[{\"name\":\"Saída\",\"kind\":\"udp\",\"udp\":{\"address\":\"127.0.0.1\",\"port\":$TRANS}}]}" > "$D/t.json"
TID=$(j "d.get('id', '')" < "$D/t.json")
[ -n "$TID" ] || { echo "   recusado:"; cat "$D/t.json"; exit 1; }
post "channels/$TID/actions/start" '{}' | j "'   iniciar:', d.get('state', d.get('errors', d))"; wait_on_air "$TID"; sleep 3
capture "$D/trans.ts" 3 "$TRANS"
ffprobe -v quiet -show_entries stream=codec_name,width,height -of csv=p=0 "$D/trans.ts" | awk 'NF && !seen[$0]++' | sed 's/^/   /'
echo "OK: fim da demonstração"
