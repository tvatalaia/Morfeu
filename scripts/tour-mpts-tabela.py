#!/usr/bin/env python3
"""Telas do Lote G: MPTS com tabela de PIDs importada do backup do mux Hitachi, em emulação.

Cria um encoder HD e um 1SEG com os mesmos PIDs, monta o MPTS pelo painel importando o
backup real (docs/04-qa/mux-hitachi), confere a prévia, coloca no ar e fotografa a lista e a
edição, também no celular. Imagens em `docs/04-qa/img/telas/` (30 a 35).

Uso: scripts/tour-mpts-tabela.py [pasta]   (binários de depuração, `npm ci` em web/, Playwright)
"""
import os, signal, subprocess, sys, tempfile, time
from pathlib import Path

import requests
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "docs/04-qa/img/telas")
OUT.mkdir(parents=True, exist_ok=True)
API_PORT, WEB_PORT = 18095, 5184
work = Path(tempfile.mkdtemp(prefix="mfmptsg-"))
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
    ids = []
    for i, (name, sid) in enumerate((("TV Atalaia HD", 8224), ("TV Atalaia 1SEG", 8248))):
        TS = {"service_id": sid, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2000}
        r = s.post(f"{B}/channels", json={"name": name, "type": "encoder",
                   "input": {"kind": "sdi", "sdi_port_id": f"decklink:0:{i}"},
                   "config": {"video": VIDEO, "audio": AUDIO, "ts": TS}, "outputs": []})
        assert r.status_code == 201, r.text
        ids.append(r.json()["id"])
    backup = ROOT / "docs/04-qa/mux-hitachi/backup_Mux_Princ_161226.xml"

    def login(p):
        p.goto(base)
        p.get_by_label("Usuário").fill(USER)
        p.get_by_label("Senha").fill(PASS)
        p.get_by_role("button", name="Entrar").click()
        expect(p.get_by_role("heading", name="Mosaico")).to_be_visible(timeout=20000)

    with sync_playwright() as pw:
        b = pw.chromium.launch()
        page = b.new_page(viewport={"width": 1440, "height": 900})
        base = f"http://127.0.0.1:{WEB_PORT}"
        login(page)
        page.goto(base + "/mpts")
        page.get_by_role("button", name="Novo MPTS").click()
        page.get_by_label("Nome", exact=True).fill("Para o mux Hitachi")
        page.get_by_label("Taxa total (kbit/s)").fill("6000")
        page.get_by_label("Destino (IP)").fill("239.30.0.1")
        page.get_by_label("Porta", exact=True).fill("5000")
        page.get_by_role("checkbox", name="TV Atalaia HD").check()
        page.get_by_role("checkbox", name="TV Atalaia 1SEG").check()
        expect(page.get_by_text("Como vai sair")).to_be_visible(timeout=10000)
        page.get_by_label("Arquivo de backup do mux").set_input_files(str(backup))
        expect(page.get_by_text("Backup lido")).to_be_visible(timeout=10000)
        page.wait_for_timeout(1200)
        shot(page, "30-mpts-importado", full=True)
        page.get_by_role("button", name="Criar MPTS").click()
        expect(page.get_by_role("heading", name="Para o mux Hitachi")).to_be_visible(timeout=10000)
        for cid in ids:
            r = s.post(f"{B}/channels/{cid}/actions/start", json={})
            assert r.status_code == 200, r.text
        page.get_by_role("button", name="Iniciar").first.click()
        page.wait_for_timeout(10000)
        shot(page, "31-mpts-tabela-no-ar", full=True)
        page.get_by_role("button", name="Editar tabelas").click()
        expect(page.get_by_text("Como vai sair")).to_be_visible(timeout=10000)
        page.wait_for_timeout(1000)
        shot(page, "32-mpts-editar-tabela", full=True)
        page.get_by_label("PID de saída de Vídeo").first.fill("273")
        page.get_by_label("PID de saída de Áudio 1").nth(1).fill("273")
        expect(page.get_by_text("A tabela tem um problema")).to_be_visible(timeout=10000)
        page.get_by_text("A tabela tem um problema").scroll_into_view_if_needed()
        shot(page, "33-mpts-conflito")

        phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=2)
        login(phone)
        phone.goto(base + "/mpts")
        phone.wait_for_timeout(2500)
        shot(phone, "34-mpts-tabela-celular", full=True)
        phone.get_by_role("button", name="Editar tabelas").click()
        expect(phone.get_by_text("Como vai sair")).to_be_visible(timeout=10000)
        phone.wait_for_timeout(1000)
        shot(phone, "35-mpts-editar-celular", full=True)
        b.close()
    print("ok")
finally:
    api.send_signal(signal.SIGTERM)
    try:
        os.killpg(vite.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
