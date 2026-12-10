#!/usr/bin/env python3
"""Passeio pelas telas do painel com canais no ar (emulação), para apresentação.

Sobe a API e o painel, cria um encoder com UDP, SRT e HLS, um decoder SRT que recebe esse
encoder e dois canais parados, fotografa as telas e depois tira o SRT do encoder (como uma
externa que perde o sinal) para fotografar os alarmes. Imagens em `docs/04-qa/img/telas/`.

Uso: scripts/tour-telas.py [pasta]   (binários de depuração, `npm ci` em web/, Playwright)
"""
import os, signal, subprocess, sys, tempfile, time
from pathlib import Path

import requests
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "docs/04-qa/img/telas")
OUT.mkdir(parents=True, exist_ok=True)
API_PORT, WEB_PORT = 18095, 5182
work = Path(tempfile.mkdtemp(prefix="mftour-"))
(work / "master.key").write_bytes(os.urandom(32))
net = work / "net"
for name, speed in (("eno1", "1000"), ("enp65s0f0", "10000"), ("enp65s0f1", "10000")):
    d = net / name
    (d / "device").mkdir(parents=True)
    for f, v in (("operstate", "up"), ("carrier", "1"), ("speed", speed), ("address", "3c:ec:ef:10:20:3" + name[-1])):
        (d / f).write_text(v)

env = dict(os.environ, MORFEU_MASTER_KEY_PATH=str(work / "master.key"), MORFEU_DB_PATH=str(work / "morfeu.db"),
           MORFEU_LISTEN=f"127.0.0.1:{API_PORT}", MORFEU_INSECURE_COOKIE="1", MORFEU_EMULATION="1",
           MORFEU_DATA_DIR=str(work / "data"), MORFEU_RUN_DIR=str(work / "run"),
           MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"), MORFEU_SYSFS_NET=str(net), MORFEU_LOG="warn")
api = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env,
                       stdout=open(work / "api.log", "w"), stderr=subprocess.STDOUT)
vite = subprocess.Popen(["npx", "vite", "--port", str(WEB_PORT), "--strictPort"], cwd=ROOT / "web",
                        env=dict(os.environ, VITE_API_PROXY=f"http://127.0.0.1:{API_PORT}"),
                        stdout=open(work / "vite.log", "w"), stderr=subprocess.STDOUT, start_new_session=True)
B = f"http://127.0.0.1:{API_PORT}/api/v1"
USER, PASS = "john", "Atalaia#Morfeu2026"


def wait(url):
    for _ in range(120):
        try:
            requests.get(url, timeout=1)
            return
        except requests.RequestException:
            time.sleep(0.5)
    sys.exit(f"não respondeu: {url}")


def shot(page, name, full=False):
    page.wait_for_timeout(600)
    page.screenshot(path=str(OUT / f"{name}.png"), full_page=full)
    print("  imagem:", name, flush=True)


try:
    wait(f"http://127.0.0.1:{API_PORT}/healthz")
    wait(f"http://127.0.0.1:{WEB_PORT}/")
    s = requests.Session()
    s.post(f"{B}/setup", json={"admin": {"username": USER, "display_name": "John Ericky", "password": PASS}})
    r = s.post(f"{B}/auth/login", json={"username": USER, "password": PASS})
    s.headers["X-Morfeu-CSRF"] = r.json()["csrf_token"]

    s.patch(f"{B}/system/network", json={"interfaces": [
        {"name": "eno1", "role": "management"}, {"name": "enp65s0f0", "role": "media"},
        {"name": "enp65s0f1", "role": "media"}]}).raise_for_status()
    for u, n, role in (("carla", "Carla Menezes", "engineering"), ("pedro", "Pedro Santos", "operator"),
                       ("diretoria", "Diretoria", "viewer")):
        s.post(f"{B}/users", json={"username": u, "display_name": n, "role": role})

    VIDEO = {"codec": "h264", "profile": "high", "width": 640, "height": 360, "fps": "30000/1001",
             "bitrate_kbps": 1200, "gop_frames": 30}
    AUDIO = [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}]
    TS = {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}
    CONFIG = {"video": VIDEO, "audio": AUDIO, "ts": TS}
    PASSPH = {"value": "externa-atalaia-2026"}

    def create(body):
        r = s.post(f"{B}/channels", json=body)
        assert r.status_code == 201, r.text
        return r.json()["id"]

    enc = create({"name": "Atalaia HD", "type": "encoder", "protected": True,
                  "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"}, "config": CONFIG, "outputs": [
                      {"name": "Mux da emissora", "kind": "udp",
                       "udp": {"address": "239.10.1.1", "port": 5000, "interface": "enp65s0f0"}},
                      {"name": "Retorno", "kind": "srt",
                       "srt": {"mode": "caller", "address": "127.0.0.1", "port": 9001, "latency_ms": 200,
                               "passphrase": PASSPH}},
                      {"name": "Íris", "kind": "hls", "hls": {"segment_s": 2, "playlist_size": 5,
                       "renditions": [{"width": 480, "height": 270, "bitrate_kbps": 500}]}}]})
    dec = create({"name": "Externa 4G", "type": "decoder",
                  "input": {"kind": "srt", "srt": {"mode": "listener", "port": 9001, "latency_ms": 200,
                                                   "passphrase": PASSPH}},
                  "config": CONFIG, "outputs": [{"name": "Switcher entrada 7", "kind": "sdi",
                                                 "sdi": {"sdi_port_id": "decklink:0:1", "format": "720p59.94"}}]})
    emb = create({"name": "Record Rede (Embratel)", "type": "decoder",
                  "input": {"kind": "udp", "udp": {"address": "239.20.0.5", "port": 5004, "interface": "enp65s0f1"}},
                  "config": CONFIG, "outputs": [{"name": "Switcher entrada 1", "kind": "sdi",
                                                 "sdi": {"sdi_port_id": "decklink:0:2", "format": "720p59.94"}}]})
    create({"name": "Atalaia Notícias (reserva)", "type": "encoder",
            "input": {"kind": "sdi", "sdi_port_id": "decklink:0:3"}, "config": CONFIG,
            "outputs": [{"name": "Mux", "kind": "udp",
                         "udp": {"address": "239.10.1.2", "port": 5000, "interface": "enp65s0f0"}}]})
    s.post(f"{B}/presets", json={"name": "HD 1080i H.264 contribuição", "type": "encoder", "config": CONFIG})
    for cid in (dec, enc):
        r = s.post(f"{B}/channels/{cid}/actions/start", json={})
        assert r.status_code == 200, r.text
    time.sleep(25)  # sinal estável, alarmes abertos, miniaturas

    with sync_playwright() as pw:
        b = pw.chromium.launch()
        page = b.new_page(viewport={"width": 1440, "height": 900})
        base = f"http://127.0.0.1:{WEB_PORT}"
        page.goto(base)
        page.get_by_label("Usuário").fill(USER)
        page.get_by_label("Senha").fill(PASS)
        page.get_by_role("button", name="Entrar").click()
        expect(page.get_by_role("heading", name="Mosaico")).to_be_visible(timeout=20000)
        page.wait_for_timeout(3000)
        shot(page, "01-mosaico")

        page.get_by_text("Atalaia HD").first.click()
        expect(page.get_by_role("heading", name="Atalaia HD")).to_be_visible()
        page.wait_for_timeout(2500)
        shot(page, "02-canal-encoder")
        shot(page, "02b-canal-encoder-completo", full=True)

        page.goto(base)
        page.get_by_text("Externa 4G").first.click()
        expect(page.get_by_role("heading", name="Externa 4G")).to_be_visible()
        page.wait_for_timeout(2500)
        shot(page, "03-canal-decoder-srt", full=True)

        page.goto(base)
        page.get_by_text("Atalaia HD").first.click()
        page.get_by_role("button", name="Editar").click()
        for tab, name in (("Geral e entrada", "05-editor-geral"), ("Vídeo", "06-editor-video"),
                          ("Áudio", "07-editor-audio"), ("Saídas", "08-editor-saidas")):
            page.get_by_role("tab", name=tab).click()
            shot(page, name)

        # a externa perde o sinal: tira a saída SRT do encoder a quente
        ch = s.get(f"{B}/channels/{enc}").json()
        srt = next(o for o in ch["outputs"] if o["kind"] == "srt")
        s.delete(f"{B}/channels/{enc}/outputs/{srt['id']}",
                 headers={"If-Match": f'"{ch["version"]}"'}).raise_for_status()
        page.goto(base)
        page.wait_for_timeout(6000)
        shot(page, "04a-mosaico-com-alarme")
        page.goto(base + "/alarmes")
        page.wait_for_timeout(1500)
        shot(page, "04-alarmes")

        for path, name in (("/presets", "09-presets"), ("/sistema", "10-sistema"),
                           ("/usuarios", "11-usuarios"), ("/auditoria", "12-auditoria")):
            page.goto(base + path)
            page.wait_for_timeout(1500)
            shot(page, name)

        phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=2)
        phone.goto(base)
        phone.get_by_label("Usuário").fill(USER)
        phone.get_by_label("Senha").fill(PASS)
        phone.get_by_role("button", name="Entrar").click()
        expect(phone.get_by_role("heading", name="Mosaico")).to_be_visible(timeout=20000)
        phone.wait_for_timeout(3000)
        shot(phone, "13-mosaico-celular")
        b.close()
    print("ok")
finally:
    api.send_signal(signal.SIGTERM)
    try:
        os.killpg(vite.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
