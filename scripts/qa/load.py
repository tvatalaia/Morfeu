#!/usr/bin/env python3
"""Teste de carga em emulação (Fase 5).

1. Capacidade: cria canais encoder pequenos (640x360) e liga um por um até o servidor
   recusar por capacidade. Para cada canal no ar, compara a CPU que o estimador previu
   com a CPU medida do processo (média de 20 s).
2. API: com os canais no ar, N clientes fazem GET /channels e GET /alarms/active sem
   parar durante D segundos, e W painéis ficam no WebSocket. Mede latência e erros.

Uso: scripts/qa/load.py [--clientes 30] [--painéis 20] [--duracao 60]
"""
import argparse, asyncio, json, os, statistics, subprocess, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import requests
import websockets

ROOT = Path(__file__).resolve().parents[2]
ap = argparse.ArgumentParser()
ap.add_argument("--porta", type=int, default=18102)
ap.add_argument("--clientes", type=int, default=30)
ap.add_argument("--paineis", type=int, default=20)
ap.add_argument("--duracao", type=int, default=60)
args = ap.parse_args()
data = Path(tempfile.mkdtemp(prefix="morfeu-carga."))
(data / "k").write_bytes(os.urandom(32))
BASE = f"http://127.0.0.1:{args.porta}"
B = f"{BASE}/api/v1"
env = dict(os.environ, MORFEU_DB_PATH=str(data / "db"), MORFEU_LISTEN=f"127.0.0.1:{args.porta}",
           MORFEU_INSECURE_COOKIE="1", MORFEU_EMULATION="1",
           MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"), MORFEU_RUN_DIR=str(data / "run"),
           MORFEU_DATA_DIR=str(data / "data"), MORFEU_MASTER_KEY_PATH=str(data / "k"), MORFEU_LOG="warn")
api = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env,
                       stdout=open(data / "api.log", "w"), stderr=subprocess.STDOUT)
HZ = os.sysconf("SC_CLK_TCK")
result = {"nucleos": os.cpu_count()}
try:
    for _ in range(80):
        try:
            if requests.get(f"{BASE}/healthz", timeout=1).ok:
                break
        except requests.RequestException:
            time.sleep(0.25)
    PW = "Correta#Cavalo9"
    requests.post(f"{B}/setup", json={"admin": {"username": "admin", "display_name": "A", "password": PW}})
    s = requests.Session()
    s.headers["X-Morfeu-CSRF"] = s.post(f"{B}/auth/login", json={"username": "admin", "password": PW}).json()["csrf_token"]

    def worker_pid(cid):
        for p in Path("/proc").iterdir():
            if p.name.isdigit():
                try:
                    cmd = (p / "cmdline").read_bytes()
                except OSError:
                    continue
                if b"morfeu-worker" in cmd and cid.encode() in cmd:
                    return int(p.name)
        return None

    def cpu_cores(pid, secs=20):
        def ticks():
            f = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            return int(f[11]) + int(f[12])
        a, t0 = ticks(), time.time()
        time.sleep(secs)
        return (ticks() - a) / HZ / (time.time() - t0)

    # --- 1. capacidade ------------------------------------------------------------------------
    chans, refusal = [], None
    for i in range(8):
        r = s.post(f"{B}/channels", json={
            "name": f"Canal {i + 1}", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": f"decklink:0:{i % 4}" if i < 4 else f"decklink:1:{i % 4}"},
            "config": {"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360,
                                 "fps": "30000/1001", "bitrate_kbps": 1200, "gop_frames": 30},
                       "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
                       "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}},
            "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19700 + i}}]})
        if r.status_code != 201:
            refusal = {"criacao": r.status_code, "detalhe": r.json().get("detail")}
            break
        cid = r.json()["id"]
        r = s.post(f"{B}/channels/{cid}/actions/start", json={})
        if r.status_code != 200:
            refusal = {"canal": i + 1, "status": r.status_code,
                       "mensagem": (r.json().get("errors") or [{}])[0].get("message", r.json().get("detail"))}
            break
        chans.append(cid)
        for _ in range(60):
            if s.get(f"{B}/channels/{cid}/status").json().get("state") == "on_air":
                break
            time.sleep(0.25)
    result["canais_no_ar"] = len(chans)
    result["recusa"] = refusal
    cap = s.get(f"{B}/system/capacity").json()
    result["capacidade_estimada"] = cap.get("cpu")
    time.sleep(3)
    measured = []
    with ThreadPoolExecutor(len(chans) or 1) as ex:
        measured = list(ex.map(lambda c: cpu_cores(worker_pid(c)), chans))
    result["cpu_medida_por_canal"] = [round(x, 2) for x in measured]
    result["cpu_medida_total"] = round(sum(measured), 2)
    states = [s.get(f"{B}/channels/{c}/status").json() for c in chans]
    result["fps_medido"] = [round((st.get("metrics") or {}).get("fps", 0), 1) for st in states]
    result["quadros_perdidos"] = [(st.get("metrics") or {}).get("dropped_frames") for st in states]

    # --- 2. API sob carga -----------------------------------------------------------------------
    stop = threading.Event()
    lat, errors = [], []

    def client():
        c = requests.Session()
        c.cookies.update(s.cookies)
        while not stop.is_set():
            for path in ("/channels", "/alarms/active"):
                t0 = time.time()
                try:
                    r = c.get(B + path, timeout=10)
                    lat.append((time.time() - t0) * 1000)
                    if r.status_code != 200:
                        errors.append(r.status_code)
                except requests.RequestException as e:
                    errors.append(type(e).__name__)

    ws_msgs = [0] * args.paineis
    ws_fail = []
    cookie = "; ".join(f"{k.name}={k.value}" for k in s.cookies)

    async def panel(i):
        try:
            async with websockets.connect(f"ws://127.0.0.1:{args.porta}/api/v1/ws",
                                          additional_headers={"Cookie": cookie}) as w:
                await w.send(json.dumps({"type": "subscribe", "topics": ["channels.status", "alarms"]}))
                while not stop.is_set():
                    try:
                        m = json.loads(await asyncio.wait_for(w.recv(), 1))
                    except asyncio.TimeoutError:
                        continue
                    ws_msgs[i] += 1
                    if m.get("type") == "ping":
                        await w.send('{"type":"pong"}')
        except Exception as e:
            ws_fail.append(repr(e))

    async def panels():
        await asyncio.gather(*(panel(i) for i in range(args.paineis)))

    wt = threading.Thread(target=lambda: asyncio.run(panels()))
    wt.start()
    threads = [threading.Thread(target=client) for _ in range(args.clientes)]
    for t in threads:
        t.start()
    fps_during = []
    t_end = time.time() + args.duracao
    while time.time() < t_end:
        time.sleep(5)
        fps_during.append([round((s.get(f"{B}/channels/{c}/status").json().get("metrics") or {}).get("fps", 0), 1) for c in chans])
    stop.set()
    for t in threads:
        t.join()
    wt.join()
    lat.sort()
    result["api"] = {
        "clientes": args.clientes, "duracao_s": args.duracao, "requisicoes": len(lat),
        "por_segundo": round(len(lat) / args.duracao), "p50_ms": round(statistics.median(lat), 1),
        "p95_ms": round(lat[int(len(lat) * 0.95)], 1), "p99_ms": round(lat[int(len(lat) * 0.99)], 1),
        "erros": len(errors), "tipos_de_erro": sorted(set(map(str, errors)))[:5],
    }
    result["websocket"] = {"paineis": args.paineis, "msgs_por_painel_min": min(ws_msgs),
                           "msgs_por_painel_max": max(ws_msgs), "falhas": ws_fail[:3]}
    result["fps_dos_canais_durante_a_carga"] = {"min": min(min(x) for x in fps_during) if fps_during else None,
                                                "amostras": fps_during[-1] if fps_during else None}
    ends = [s.get(f"{B}/channels/{c}/status") for c in chans]
    result["estados_no_fim"] = [r.json().get("state") if r.ok else f"HTTP {r.status_code}: {r.text[:120]}" for r in ends]
finally:
    api.terminate()
    api.wait(timeout=30)
print(json.dumps(result, indent=2, ensure_ascii=False))
