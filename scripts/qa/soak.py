#!/usr/bin/env python3
"""Teste de longa duração em emulação (Fase 5).

Sobe a API em emulação com dois canais encadeados — encoder "Programa" (SDI de teste →
UDP + SRT caller cifrado + HLS) e decoder "Retorno" (SRT listener → SDI emulado) — e,
durante DURAÇÃO segundos, provoca falhas alternadas a cada INTERVALO:

  * queda do SRT: a saída SRT do encoder sai a quente e volta 20 s depois;
  * morte do worker do encoder (SIGKILL): o watchdog tem de pô-lo de volta.

A cada 15 s grava memória (RSS), descritores, threads e estado dos processos, a latência
do GET /channels e o tráfego do WebSocket. No fim, escreve o resumo em JSON.

Uso: scripts/qa/soak.py [--duracao 3600] [--intervalo 300] [--saida pasta]
Precisa: cargo build dos binários de depuração; pip install requests websockets.
"""
import argparse, asyncio, csv, json, os, signal, statistics, subprocess, sys, tempfile, threading, time
from pathlib import Path

import requests
import websockets

ROOT = Path(__file__).resolve().parents[2]
ap = argparse.ArgumentParser()
ap.add_argument("--duracao", type=int, default=3600)
ap.add_argument("--intervalo", type=int, default=300)
ap.add_argument("--saida", default=None)
ap.add_argument("--porta", type=int, default=18097)
args = ap.parse_args()

out = Path(args.saida or tempfile.mkdtemp(prefix="morfeu-soak."))
out.mkdir(parents=True, exist_ok=True)
data = Path(tempfile.mkdtemp(prefix="morfeu-soak-dados."))
(data / "master.key").write_bytes(os.urandom(32))
B = f"http://127.0.0.1:{args.porta}/api/v1"
env = dict(os.environ,
           MORFEU_DB_PATH=str(data / "morfeu.db"), MORFEU_LISTEN=f"127.0.0.1:{args.porta}",
           MORFEU_INSECURE_COOKIE="1", MORFEU_EMULATION="1",
           MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"),
           MORFEU_RUN_DIR=str(data / "run"), MORFEU_DATA_DIR=str(data / "data"),
           MORFEU_MASTER_KEY_PATH=str(data / "master.key"), MORFEU_LOG="warn")
api_log = open(out / "api.log", "w")
api = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env, stdout=api_log, stderr=subprocess.STDOUT)
import atexit
atexit.register(lambda: api.poll() is None and api.send_signal(signal.SIGTERM))

def log(msg):
    line = f"{time.strftime('%H:%M:%S')} {msg}"
    print(line, flush=True)
    with open(out / "eventos.log", "a") as f:
        f.write(line + "\n")

for _ in range(80):
    try:
        if requests.get(f"http://127.0.0.1:{args.porta}/healthz", timeout=1).ok:
            break
    except requests.RequestException:
        time.sleep(0.25)

s = requests.Session()
s.post(f"{B}/setup", json={"admin": {"username": "john", "display_name": "John", "password": "Correta#Cavalo9"}})
r = s.post(f"{B}/auth/login", json={"username": "john", "password": "Correta#Cavalo9"})
s.headers["X-Morfeu-CSRF"] = r.json()["csrf_token"]
cookie = "; ".join(f"{c.name}={c.value}" for c in s.cookies)

VIDEO = {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
         "bitrate_kbps": 1200, "gop_frames": 30}
AUDIO = [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}]
TS = {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}
CONFIG = {"video": VIDEO, "audio": AUDIO, "ts": TS}
SRT_OUT = {"name": "Para o retorno", "kind": "srt",
           "srt": {"mode": "caller", "address": "127.0.0.1", "port": 19800, "latency_ms": 200,
                   "passphrase": {"value": "senha-do-soak-2026"}}}

def create(body):
    r = s.post(f"{B}/channels", json=body)
    assert r.status_code == 201, r.text
    return r.json()["id"]

enc = create({"name": "Programa", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
              "config": CONFIG, "outputs": [
                  {"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19801}},
                  SRT_OUT,
                  {"name": "Íris", "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 5,
                                                          "renditions": [{"width": 480, "height": 270, "bitrate_kbps": 500}]}}]})
dec = create({"name": "Retorno", "type": "decoder",
              "input": {"kind": "srt", "srt": {"mode": "listener", "port": 19800, "latency_ms": 200,
                                               "passphrase": {"value": "senha-do-soak-2026"}}},
              "config": CONFIG, "outputs": [{"name": "SDI 2", "kind": "sdi",
                                             "sdi": {"sdi_port_id": "decklink:0:1", "format": "720p59.94"}}]})
for cid in (dec, enc):
    r = s.post(f"{B}/channels/{cid}/actions/start", json={})
    assert r.status_code == 200, r.text

def state(cid):
    return s.get(f"{B}/channels/{cid}/status", timeout=5).json()["state"]

def input_present(cid):
    m = s.get(f"{B}/channels/{cid}/status", timeout=5).json().get("metrics") or {}
    return m.get("input_present")

def wait_input(cid, want, limit):
    """O decoder segue "no ar" com o slate na saída SDI; a entrada é que some e volta."""
    t0 = time.time()
    while time.time() - t0 < limit:
        try:
            if input_present(cid) is want:
                return round(time.time() - t0, 2)
        except requests.RequestException:
            pass
        time.sleep(0.2)
    return None

def wait_state(cid, want, limit):
    t0 = time.time()
    while time.time() - t0 < limit:
        try:
            if state(cid) == want:
                return time.time() - t0
        except requests.RequestException:
            pass
        time.sleep(0.2)
    return None

assert wait_state(enc, "on_air", 30) is not None and wait_state(dec, "on_air", 30) is not None, "não subiu"
log("dois canais no ar")

# --- WebSocket: conta as mensagens e as quedas da conexão -------------------------------
ws_stats = {"msgs": 0, "reconnects": 0, "alarm_msgs": 0}
stop = threading.Event()

async def ws_loop():
    url = f"ws://127.0.0.1:{args.porta}/api/v1/ws"
    while not stop.is_set():
        try:
            async with websockets.connect(url, additional_headers={"Cookie": cookie}) as w:
                await w.send(json.dumps({"type": "subscribe", "topics": ["channels.status", "channels.events", "alarms"]}))
                while not stop.is_set():
                    try:
                        m = json.loads(await asyncio.wait_for(w.recv(), 1))
                    except asyncio.TimeoutError:
                        continue
                    ws_stats["msgs"] += 1
                    if m.get("type") == "ping":
                        await w.send('{"type":"pong"}')
                    if str(m.get("type", "")).startswith("alarm."):
                        ws_stats["alarm_msgs"] += 1
        except Exception:
            ws_stats["reconnects"] += 1
            await asyncio.sleep(1)

threading.Thread(target=lambda: asyncio.run(ws_loop()), daemon=True).start()

# --- amostras ------------------------------------------------------------------------------
def procs():
    found = {"api": api.pid}
    for p in Path("/proc").iterdir():
        if not p.name.isdigit():
            continue
        try:
            cmd = (p / "cmdline").read_bytes().split(b"\0")
        except OSError:
            continue
        if cmd and cmd[0].endswith(b"morfeu-worker"):
            joined = b" ".join(cmd).decode(errors="replace")
            for name, cid in (("enc", enc), ("dec", dec)):
                if cid in joined:
                    found[name] = int(p.name)
    return found

def proc_stat(pid):
    try:
        st = (Path(f"/proc/{pid}/status")).read_text()
        rss = int(next(l for l in st.splitlines() if l.startswith("VmRSS")).split()[1])
        thr = int(next(l for l in st.splitlines() if l.startswith("Threads")).split()[1])
        fds = len(os.listdir(f"/proc/{pid}/fd"))
        return rss, fds, thr
    except (OSError, StopIteration):
        return None, None, None

lat = []
rows = []
fields = ["t", "enc_state", "dec_state", "dec_input", "alarms_open", "ws_msgs", "ws_reconnects", "get_ms"]
for n in ("api", "enc", "dec"):
    fields += [f"{n}_pid", f"{n}_rss_kb", f"{n}_fds", f"{n}_threads"]

def sample(t):
    t0 = time.time()
    try:
        s.get(f"{B}/channels", timeout=5).raise_for_status()
        ms = (time.time() - t0) * 1000
    except requests.RequestException:
        ms = None
    lat.append(ms)
    row = {"t": round(t), "get_ms": None if ms is None else round(ms, 1),
           "ws_msgs": ws_stats["msgs"], "ws_reconnects": ws_stats["reconnects"]}
    try:
        row["enc_state"], row["dec_state"] = state(enc), state(dec)
        row["dec_input"] = input_present(dec)
        row["alarms_open"] = len(s.get(f"{B}/alarms/active", timeout=5).json()["items"])
    except requests.RequestException:
        pass
    for name, pid in procs().items():
        row[f"{name}_pid"] = pid
        row[f"{name}_rss_kb"], row[f"{name}_fds"], row[f"{name}_threads"] = proc_stat(pid)
    rows.append(row)

faults = []

def srt_cut():
    """Tira a saída SRT do encoder a quente (como o operador faz no painel) e põe de volta."""
    ch = s.get(f"{B}/channels/{enc}").json()
    srt = next(o for o in ch["outputs"] if o["kind"] == "srt")
    t0 = time.time()
    r = s.delete(f"{B}/channels/{enc}/outputs/{srt['id']}", headers={"If-Match": f'"{ch["version"]}"'})
    assert r.ok, r.text
    lost = wait_input(dec, False, 15)
    dec_state_during = state(dec)
    time.sleep(20)
    r = s.post(f"{B}/channels/{enc}/outputs", json=SRT_OUT)
    assert r.ok, r.text
    back = wait_input(dec, True, 30)
    faults.append({"tipo": "queda_srt", "t": round(t0 - start), "decoder_sem_entrada_em_s": lost,
                   "estado_do_decoder_sem_entrada": dec_state_during,
                   "entrada_de_volta_em_s": back})
    log(f"queda do SRT: decoder sem entrada em {lost} s (estado {dec_state_during}); entrada de volta {back} s depois do SRT voltar")

def kill_worker():
    pid = procs().get("enc")
    t0 = time.time()
    if pid:
        os.kill(pid, signal.SIGKILL)
    # espera o processo novo (outro pid) e o canal no ar
    back = None
    while time.time() - t0 < 60:
        p = procs().get("enc")
        try:
            if p and p != pid and state(enc) == "on_air":
                back = round(time.time() - t0, 2)
                break
        except requests.RequestException:
            pass
        time.sleep(0.2)
    dec_back = wait_input(dec, True, 60)
    faults.append({"tipo": "kill_worker", "t": round(t0 - start), "pid": pid,
                   "encoder_no_ar_de_novo_em_s": back,
                   "entrada_do_decoder_de_volta_em_s": dec_back and round(time.time() - t0, 2)})
    log(f"SIGKILL no worker {pid}: encoder no ar de novo em {back} s; decoder recebendo de novo")

start = time.time()
next_fault = start + args.intervalo
kind = 0
try:
    while time.time() - start < args.duracao:
        sample(time.time() - start)
        if time.time() >= next_fault:
            (srt_cut if kind % 2 == 0 else kill_worker)()
            kind += 1
            next_fault = time.time() + args.intervalo
        time.sleep(15)
    sample(time.time() - start)
finally:
    stop.set()
    with open(out / "amostras.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
        w.writeheader()
        w.writerows(rows)

def growth(name):
    v = [r.get(f"{name}_rss_kb") for r in rows]
    v = [x for x in v if x]
    if len(v) < 4:
        return None
    q = max(1, len(v) // 4)
    return {"inicio_mb": round(statistics.mean(v[:q]) / 1024, 1),
            "fim_mb": round(statistics.mean(v[-q:]) / 1024, 1),
            "max_mb": round(max(v) / 1024, 1)}

def fds(name):
    v = [r.get(f"{name}_fds") for r in rows if r.get(f"{name}_fds")]
    return {"min": min(v), "max": max(v), "fim": v[-1]} if v else None

ok_lat = sorted(x for x in lat if x is not None)
events = s.get(f"{B}/alarms/history?limit=500").json()["items"]
summary = {
    "duracao_s": round(time.time() - start), "amostras": len(rows),
    "memoria": {n: growth(n) for n in ("api", "enc", "dec")},
    "descritores": {n: fds(n) for n in ("api", "enc", "dec")},
    "api_get_channels_ms": {"p50": round(statistics.median(ok_lat), 1),
                            "p99": round(ok_lat[int(len(ok_lat) * 0.99) - 1], 1) if ok_lat else None,
                            "falhas": sum(1 for x in lat if x is None)},
    "websocket": ws_stats,
    "falhas_provocadas": faults,
    "alarmes": sorted({(a["code"], a["channel_name"]) for a in events}),
    "alarmes_abertos_no_fim": len(s.get(f"{B}/alarms/active").json()["items"]),
    "estado_final": {"Programa": state(enc), "Retorno": state(dec)},
    "api_viva": api.poll() is None,
}
(out / "resumo.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False))
print(json.dumps(summary, indent=2, ensure_ascii=False))
api.send_signal(signal.SIGTERM)
api.wait(timeout=20)
log(f"fim; resultados em {out}")
