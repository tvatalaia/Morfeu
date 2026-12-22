#!/usr/bin/env python3
"""Monta no Morfeu (emulação) a mesma programação do mux Hitachi e grava a saída do MPTS.

HD 8224 (PMT 257, vídeo 273, 4 áudios 274-277) e 1SEG 8248 (PMT 0x1FC8, vídeo 641, áudio 643),
num MPTS com TSID/ONID 2305. Vídeo em resolução reduzida (a máquina de testes tem 2 núcleos):
o que se compara aqui são as tabelas e os PIDs, não a imagem.
Uso: simula_morfeu.py <raiz do morfeu> <arquivo .ts de saída>
"""
import os, signal, subprocess, sys, tempfile, time
from pathlib import Path

import requests

ROOT, OUT = Path(sys.argv[1]), Path(sys.argv[2])
PORT, MUX_PORT = 18093, 19900
work = Path(tempfile.mkdtemp(prefix="mfhit-"))
(work / "master.key").write_bytes(os.urandom(32))
env = dict(os.environ, MORFEU_MASTER_KEY_PATH=str(work / "master.key"), MORFEU_DB_PATH=str(work / "db"),
           MORFEU_LISTEN=f"127.0.0.1:{PORT}", MORFEU_INSECURE_COOKIE="1", MORFEU_EMULATION="1",
           MORFEU_DATA_DIR=str(work / "data"), MORFEU_RUN_DIR=str(work / "run"),
           MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"), MORFEU_LOG="warn")
api = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env,
                       stdout=open(work / "api.log", "w"), stderr=subprocess.STDOUT)
B = f"http://127.0.0.1:{PORT}/api/v1"
try:
    for _ in range(80):
        try:
            requests.get(f"http://127.0.0.1:{PORT}/healthz", timeout=1)
            break
        except requests.RequestException:
            time.sleep(0.25)
    s = requests.Session()
    s.post(f"{B}/setup", json={"admin": {"username": "john", "display_name": "John", "password": "Atalaia#Morfeu2026"}})
    r = s.post(f"{B}/auth/login", json={"username": "john", "password": "Atalaia#Morfeu2026"})
    s.headers["X-Morfeu-CSRF"] = r.json()["csrf_token"]

    def ts(sid, pmt, video, name, rate):
        return {"tsid": 2305, "onid": 2305, "service_id": sid, "service_name": name, "provider": "TV ATALAIA",
                "pmt_pid": pmt, "pcr_pid": video, "video_pid": video, "mux_rate_kbps": rate}

    hd = {"name": "TV Atalaia HD", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
          "config": {"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360,
                               "fps": "30000/1001", "bitrate_kbps": 1500, "gop_frames": 30},
                     "audio": [{"pairs": [i + 1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por",
                                "pid": 274 + i} for i in range(4)],
                     "ts": ts(8224, 257, 273, "TV Atalaia HD", 2600)},
          "outputs": []}
    oneseg = {"name": "TV Atalaia 1SEG", "type": "encoder",
              "input": {"kind": "sdi", "sdi_port_id": "decklink:0:1"},
              "config": {"video": {"codec": "h264", "profile": "baseline", "width": 320, "height": 240,
                                   "fps": "30000/1001", "bitrate_kbps": 250, "gop_frames": 30},
                         "audio": [{"pairs": [1], "codec": "he_aac_v2", "bitrate_kbps": 48, "lang": "por",
                                    "pid": 643}],
                         "ts": ts(8248, 8136, 641, "TV Atalaia 1SEG", 420)},
              "outputs": []}
    ids = []
    for body in (hd, oneseg):
        r = s.post(f"{B}/channels", json=body)
        print(body["name"], r.status_code, "" if r.ok else r.text)
        r.raise_for_status()
        ids.append(r.json()["id"])
    r = s.post(f"{B}/muxes", json={"name": "Mux principal", "tsid": 2305, "mux_rate_kbps": 3200,
                                    "output": {"address": "127.0.0.1", "port": MUX_PORT},
                                    "members": [{"channel_id": i} for i in ids]})
    print("MPTS", r.status_code, "" if r.ok else r.text)
    r.raise_for_status()
    mux = r.json()
    for i in ids:
        s.post(f"{B}/channels/{i}/actions/start", json={}).raise_for_status()
    s.post(f"{B}/muxes/{mux['id']}/actions/start", json={}).raise_for_status()
    time.sleep(10)
    subprocess.run(["tsp", "--brazil", "-I", "ip", str(MUX_PORT), "-P", "until", "-s", "12",
                    "-O", "file", str(OUT)], check=True, timeout=60)
    print("membros:", [(m["service_id"], m["pid_offset"]) for m in s.get(f"{B}/muxes/{mux['id']}").json()["members"]])
finally:
    api.send_signal(signal.SIGTERM)
    time.sleep(2)
