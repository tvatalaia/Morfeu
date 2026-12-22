#!/usr/bin/env python3
"""Telas do MPTS (vários canais num só transport stream), em emulação.

Cria dois encoders com os mesmos PIDs e Service ID (o caso comum), monta o MPTS pelo painel
(com a proposta de remapeamento), coloca tudo no ar e fotografa, também no celular.
Imagens em `docs/04-qa/img/telas/`.

Uso: scripts/tour-mpts.py [pasta]   (binários de depuração, `npm ci` em web/, Playwright)
"""
import os, signal, subprocess, sys, tempfile, time
from pathlib import Path

import requests
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "docs/04-qa/img/telas")
OUT.mkdir(parents=True, exist_ok=True)
API_PORT, WEB_PORT = 18094, 5183
work = Path(tempfile.mkdtemp(prefix="mfmpts-"))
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
    ids = []
    for i, name in enumerate(("Atalaia HD", "Atalaia Notícias")):
        r = s.post(f"{B}/channels", json={"name": name, "type": "encoder",
                   "input": {"kind": "sdi", "sdi_port_id": f"decklink:0:{i}"}, "config": CONFIG, "outputs": []})
        assert r.status_code == 201, r.text
        ids.append(r.json()["id"])

    with sync_playwright() as pw:
        b = pw.chromium.launch()
        page = b.new_page(viewport={"width": 1440, "height": 900})
        base = f"http://127.0.0.1:{WEB_PORT}"
        page.goto(base)
        page.get_by_label("Usuário").fill(USER)
        page.get_by_label("Senha").fill(PASS)
        page.get_by_role("button", name="Entrar").click()
        expect(page.get_by_role("heading", name="Mosaico")).to_be_visible(timeout=20000)

        page.goto(base + "/mpts")
        expect(page.get_by_text("Nenhum MPTS configurado.")).to_be_visible()
        shot(page, "20-mpts-vazio")
        page.get_by_role("button", name="Novo MPTS").click()
        page.get_by_label("Nome").fill("Modulador ISDB-T")
        page.get_by_label("Taxa total (kbit/s)").fill("6000")
        page.get_by_label("Destino (IP)").fill("239.30.0.1")
        page.get_by_label("Porta").fill("5000")
        page.get_by_label("Atalaia HD").check()
        page.get_by_label("Atalaia Notícias").check()
        shot(page, "21-mpts-novo")
        page.get_by_role("button", name="Criar MPTS").click()
        expect(page.get_by_text("O servidor propõe:")).to_be_visible()
        shot(page, "22-mpts-remapeamento")
        page.get_by_role("button", name="Aceitar remapeamento e criar").click()
        expect(page.get_by_role("heading", name="Modulador ISDB-T")).to_be_visible()
        shot(page, "23-mpts-criado")

        for cid in ids:
            r = s.post(f"{B}/channels/{cid}/actions/start", json={})
            assert r.status_code == 200, r.text
        page.get_by_role("button", name="Iniciar").first.click()
        page.wait_for_timeout(12000)
        shot(page, "24-mpts-no-ar", full=True)

        phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=2)
        phone.goto(base)
        phone.get_by_label("Usuário").fill(USER)
        phone.get_by_label("Senha").fill(PASS)
        phone.get_by_role("button", name="Entrar").click()
        expect(phone.get_by_role("heading", name="Mosaico")).to_be_visible(timeout=20000)
        phone.goto(base + "/mpts")
        phone.wait_for_timeout(3000)
        shot(phone, "25-mpts-celular", full=True)
        b.close()
    print("ok")
finally:
    api.send_signal(signal.SIGTERM)
    try:
        os.killpg(vite.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
