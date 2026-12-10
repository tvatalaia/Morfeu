#!/usr/bin/env python3
"""Demonstração da Fase 6 em emulação, com capturas de tela do painel.

Sobe a API (emulação) com duas placas de rede de mentira e o painel (vite), e percorre:
assistente com hardware, Sistema → Rede, validação enquanto digita, interface de mídia
nas saídas, alarme REDE_SEM_LINK e o alerta sonoro do mosaico.

Uso: scripts/demo-fase-6.py [pasta das imagens]   (binários de depuração compilados,
     `npm ci` feito em web/ e Playwright com Chromium instalado)
"""
import os, signal, subprocess, sys, tempfile, time, urllib.request
from pathlib import Path

from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
OUT = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "docs/04-qa/img/fase-6")
OUT.mkdir(parents=True, exist_ok=True)
API_PORT, WEB_PORT = 18096, 5181
work = Path(tempfile.mkdtemp(prefix="mf6-"))

# placas de rede de mentira: gestão e mídia
net = work / "net"
for name, speed in (("enp1s0", "1000"), ("enp2s0", "10000")):
    d = net / name
    (d / "device").mkdir(parents=True)
    for f, v in (("operstate", "up"), ("carrier", "1"), ("speed", speed), ("address", "02:00:00:00:00:0" + name[3])):
        (d / f).write_text(v)

(work / "master.key").write_bytes(os.urandom(32))
env = dict(os.environ, MORFEU_MASTER_KEY_PATH=str(work / "master.key"), MORFEU_DB_PATH=str(work / "morfeu.db"), MORFEU_LISTEN=f"127.0.0.1:{API_PORT}",
           MORFEU_INSECURE_COOKIE="1", MORFEU_EMULATION="1", MORFEU_DATA_DIR=str(work / "data"),
           MORFEU_RUN_DIR=str(work / "run"), MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"),
           MORFEU_SYSFS_NET=str(net), MORFEU_LOG="warn")
procs = [
    subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env, stdout=open(work / "api.log", "w"), stderr=subprocess.STDOUT),
    subprocess.Popen(["npx", "vite", "--port", str(WEB_PORT), "--strictPort"], cwd=ROOT / "web",
                     env=dict(os.environ, VITE_API_PROXY=f"http://127.0.0.1:{API_PORT}"),
                     stdout=open(work / "vite.log", "w"), stderr=subprocess.STDOUT, start_new_session=True),
]


def wait(url):
    for _ in range(120):
        try:
            urllib.request.urlopen(url, timeout=1)
            return
        except Exception:
            time.sleep(0.5)
    sys.exit(f"não respondeu: {url}")


def shot(page, name):
    page.wait_for_timeout(400)
    page.screenshot(path=str(OUT / f"{name}.png"), full_page=False)
    print("  imagem:", name)


try:
    wait(f"http://127.0.0.1:{API_PORT}/healthz")
    wait(f"http://127.0.0.1:{WEB_PORT}/")
    with sync_playwright() as pw:
        b = pw.chromium.launch()
        page = b.new_page(viewport={"width": 1280, "height": 860})
        base = f"http://127.0.0.1:{WEB_PORT}"

        print("1. Assistente: etapa de hardware")
        page.goto(base)
        expect(page.get_by_text("DeckLink (emulada)")).to_be_visible(timeout=20000)
        shot(page, "assistente-hardware")
        page.get_by_role("button", name="Continuar").click()
        page.get_by_label("Nome de exibição").fill("Engenharia Atalaia")
        page.get_by_label("Senha").fill("Atalaia-Morfeu-2026")
        page.get_by_role("button", name="Criar administrador").click()
        expect(page.get_by_role("heading", name="Mosaico")).to_be_visible(timeout=20000)

        print("2. Sistema → Rede: gestão e mídia")
        page.get_by_role("link", name="Sistema").click()
        page.get_by_label("Papel de enp1s0").select_option("management")
        page.get_by_label("Papel de enp2s0").select_option("media")
        page.get_by_role("button", name="Salvar papéis").click()
        expect(page.get_by_role("button", name="Salvar papéis")).to_be_disabled()
        page.get_by_role("heading", name="Rede").scroll_into_view_if_needed()
        shot(page, "sistema-rede")
        # tentar deixar sem gestão
        page.get_by_label("Papel de enp1s0").select_option("media")
        page.get_by_role("button", name="Salvar papéis").click()
        expect(page.get_by_text("pelo menos uma interface de gestão")).to_be_visible()
        shot(page, "sistema-rede-sem-gestao")
        page.get_by_role("button", name="Descartar").click()

        print("3. Editor: validação enquanto digita")
        page.get_by_role("link", name="Mosaico").click()
        page.get_by_role("button", name="Novo canal").click()
        page.get_by_label("Nome do canal").fill("Atalaia HD")
        page.get_by_role("tab", name="Vídeo").click()
        page.get_by_label("Taxa (kbit/s)").fill("200000")
        expect(page.get_by_role("button", name="Criar canal")).to_be_disabled(timeout=5000)
        shot(page, "editor-validacao")
        page.get_by_label("Taxa (kbit/s)").fill("12000")
        expect(page.get_by_role("button", name="Criar canal")).to_be_enabled(timeout=5000)

        print("4. Editor: saída UDP só em interface de mídia")
        page.get_by_role("tab", name="Saídas").click()
        page.get_by_role("button", name="Adicionar saída").click()
        sel = page.get_by_role("combobox", name="Interface de rede")
        sel.select_option("enp2s0")
        sel.scroll_into_view_if_needed()
        shot(page, "editor-interface-midia")

        print("5. Interface de mídia sem link → REDE_SEM_LINK")
        (net / "enp2s0/carrier").write_text("0")
        (net / "enp2s0/operstate").write_text("down")
        page.goto(base + "/alarmes")
        expect(page.get_by_text("REDE_SEM_LINK")).to_be_visible(timeout=15000)
        shot(page, "alarme-rede-sem-link")

        print("6. Mosaico com alerta sonoro")
        page.goto(base + "/")
        page.get_by_label("Alerta sonoro em alarme crítico").check()
        shot(page, "mosaico-alerta-sonoro")
        b.close()
    print("ok")
finally:
    for p in procs:
        try:
            os.killpg(p.pid, signal.SIGTERM) if p.args[0] == "npx" else p.terminate()
        except ProcessLookupError:
            pass
