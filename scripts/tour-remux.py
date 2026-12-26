#!/usr/bin/env python3
"""Telas do re-mux de BTS (ADR-009, H1 e H2), em emulação.

Cria um re-mux (canal 35 do mux → canal 22 da retransmissora), manda o BTS de teste em
tempo real para a entrada dele, coloca no ar e fotografa a lista (com o de/para da NIT lido
do sinal) e o formulário, também no celular. Depois muda a transmissão (H2: camada B em
64QAM 3/4) e fotografa o uso de cada camada e o editor. Por fim (H3) põe um Morfeu Edge
(processo `morfeu-worker edge`) na "retransmissora", troca a saída para SRT e fotografa o
enlace e o formulário. Imagens em `docs/04-qa/img/telas/` (40 a 51).

Uso: scripts/tour-remux.py [pasta]   (binários de depuração, `npm ci` em web/, Playwright)
"""
import os, signal, subprocess, sys, tempfile, time
from pathlib import Path

import requests
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "docs/04-qa/img/telas")
OUT.mkdir(parents=True, exist_ok=True)
API_PORT, WEB_PORT = 18096, 5185
work = Path(tempfile.mkdtemp(prefix="mfremux-"))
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

    import socket
    import threading

    bts = Path(tempfile.mkdtemp(prefix="mfbts-")) / "entrada.bts"
    subprocess.run(["cargo", "run", "-q", "-p", "morfeu-core", "--example", "bts_remux", "--",
                    str(bts), str(bts.with_name("saida.bts")), "22", "1802"], cwd=ROOT, check=True)
    data = bts.read_bytes()
    sock_in = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock_in.bind(("127.0.0.1", 0))
    port_in = sock_in.getsockname()[1]
    sock_in.close()
    sink = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sink.bind(("127.0.0.1", 0))
    port_out = sink.getsockname()[1]
    running = True

    def feed():
        tx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        step = 7 * 204
        per_sec = 32_507_936 / 8 / step
        while running:
            t0 = time.monotonic()
            for k, i in enumerate(range(0, len(data), step)):
                if not running:
                    return
                tx.sendto(data[i:i + step], ("127.0.0.1", port_in))
                if k % 50 == 49:
                    lag = t0 + (k + 1) / per_sec - time.monotonic()
                    if lag > 0:
                        time.sleep(lag)

    def drain():
        sink.settimeout(0.5)
        while running:
            try:
                sink.recv(65536)
            except OSError:
                pass

    threading.Thread(target=feed, daemon=True).start()
    threading.Thread(target=drain, daemon=True).start()
    r = s.post(f"{B}/remuxes", json={"name": "Retransmissora Itabaiana",
               "input": {"address": "127.0.0.1", "port": port_in},
               "output": {"address": "127.0.0.1", "port": port_out}, "output_rtp": True,
               "patch": {"channel": 22, "area_code": 1802, "ts_name": "TV ATALAIA ITABAIANA"}})
    assert r.status_code == 201, r.text
    rid = r.json()["id"]
    assert s.post(f"{B}/remuxes/{rid}/actions/start", json={}).status_code == 200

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
        page.goto(base + "/remux")
        expect(page.get_by_text("Para a retransmissora")).to_be_visible(timeout=20000)
        page.wait_for_timeout(3500)
        shot(page, "40-remux-no-ar", full=True)
        page.get_by_role("button", name="Novo re-mux").click()
        page.get_by_label("Canal físico").fill("40")
        page.wait_for_timeout(300)
        shot(page, "41-remux-novo", full=True)

        phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=2)
        login(phone)
        phone.goto(base + "/remux")
        expect(phone.get_by_text("Para a retransmissora")).to_be_visible(timeout=20000)
        phone.wait_for_timeout(3500)
        shot(phone, "42-remux-celular", full=True)
        phone.get_by_role("button", name="Editar").click()
        phone.wait_for_timeout(500)
        shot(phone, "43-remux-editar-celular", full=True)

        # H2: transmissão nova com B em 64QAM 3/4
        cur = s.get(f"{B}/remuxes/{rid}").json()
        layout = {"mode": 3, "guard": "1/16", "partial": True, "layers": [
            {"segments": 1, "modulation": "QPSK", "code_rate": "2/3", "interleaving": 2, "source": "A"},
            {"segments": 12, "modulation": "64QAM", "code_rate": "3/4", "interleaving": 2, "source": "B"}]}
        r = s.patch(f"{B}/remuxes/{rid}", json={"layout": layout},
                    headers={"If-Match": f'"{cur["version"]}"'})
        assert r.status_code == 200, r.text
        page.goto(base + "/remux")
        expect(page.get_by_text("Descartados")).to_be_visible(timeout=20000)
        page.wait_for_timeout(3500)
        shot(page, "44-remux-remontando", full=True)
        page.get_by_role("button", name="Editar").click()
        page.get_by_label("Modulação").nth(1).select_option("QPSK")
        page.get_by_label("Código (FEC)").nth(1).select_option("1/2")
        page.wait_for_timeout(300)
        shot(page, "45-remux-transmissao-nova", full=True)
        phone.goto(base + "/remux")
        expect(phone.get_by_text("Descartados")).to_be_visible(timeout=20000)
        phone.wait_for_timeout(3500)
        shot(phone, "46-remux-remontando-celular", full=True)
        phone.get_by_role("button", name="Editar").click()
        phone.wait_for_timeout(500)
        shot(phone, "47-remux-transmissao-celular", full=True)

        # H3: Morfeu Edge na "retransmissora" e saída SRT
        import json as _json
        s_edge = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s_edge.bind(("127.0.0.1", 0))
        p_edge = s_edge.getsockname()[1]
        s_edge.close()
        p_status = 18190
        edge_cfg = work / "edge.json"
        edge_cfg.write_text(_json.dumps({
            "version": 1, "name": "Itabaiana",
            "input": {"mode": "listener", "address": "127.0.0.1", "port": p_edge, "latency_ms": 1000},
            "passphrase": "senha-da-retransmissora",
            "output": {"address": "127.0.0.1", "port": port_out},
            "status_listen": f"127.0.0.1:{p_status}"}))
        edge = subprocess.Popen([str(ROOT / "target/debug/morfeu-worker"), "edge", str(edge_cfg)],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            cur = s.get(f"{B}/remuxes/{rid}").json()
            r = s.patch(f"{B}/remuxes/{rid}", json={
                "output_srt": {"mode": "caller", "address": "127.0.0.1", "port": p_edge, "latency_ms": 1000,
                               "passphrase": {"value": "senha-da-retransmissora"}},
                "edge_status_url": f"http://127.0.0.1:{p_status}/status"},
                headers={"If-Match": f'"{cur["version"]}"'})
            assert r.status_code == 200, r.text
            page.goto(base + "/remux")
            expect(page.get_by_text("Entregando", exact=False)).to_be_visible(timeout=30000)
            page.wait_for_timeout(4000)
            shot(page, "48-remux-srt-enlace", full=True)
            page.get_by_role("button", name="Editar").click()
            page.wait_for_timeout(300)
            shot(page, "49-remux-srt-form", full=True)
            phone.goto(base + "/remux")
            expect(phone.get_by_text("Entregando", exact=False)).to_be_visible(timeout=30000)
            phone.wait_for_timeout(3000)
            shot(phone, "50-remux-srt-celular", full=True)
            phone.get_by_role("button", name="Editar").click()
            phone.wait_for_timeout(500)
            shot(phone, "51-remux-srt-form-celular", full=True)
        finally:
            edge.terminate()
        b.close()
    running = False
    print("ok")
finally:
    api.send_signal(signal.SIGTERM)
    try:
        os.killpg(vite.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
