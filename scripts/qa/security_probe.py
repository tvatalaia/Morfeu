#!/usr/bin/env python3
"""Testes ativos de segurança contra a API em emulação (Fase 5).

Cada verificação imprime OK ou FALHA com o detalhe; sai com 1 se alguma falhar.
Uso: scripts/qa/security_probe.py [--porta 18100]   (binários de depuração compilados;
pip install requests websockets)
"""
import argparse, asyncio, io, json, os, subprocess, sys, tempfile, time
from pathlib import Path

import requests
import websockets

ROOT = Path(__file__).resolve().parents[2]
ap = argparse.ArgumentParser()
ap.add_argument("--porta", type=int, default=18100)
args = ap.parse_args()
data = Path(tempfile.mkdtemp(prefix="morfeu-sec."))
(data / "master.key").write_bytes(os.urandom(32))
BASE = f"http://127.0.0.1:{args.porta}"
B = f"{BASE}/api/v1"
env = dict(os.environ, MORFEU_DB_PATH=str(data / "db"), MORFEU_LISTEN=f"127.0.0.1:{args.porta}",
           MORFEU_EMULATION="1", MORFEU_INSECURE_COOKIE="1",
           MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"), MORFEU_RUN_DIR=str(data / "run"),
           MORFEU_DATA_DIR=str(data / "data"), MORFEU_MASTER_KEY_PATH=str(data / "master.key"),
           MORFEU_LOG="info")
log_path = data / "api.log"
api = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env,
                       stdout=open(log_path, "w"), stderr=subprocess.STDOUT)
results = []

def check(name, ok, detail=""):
    results.append((name, ok, detail))
    print(f"{'OK   ' if ok else 'FALHA'} {name}{(' — ' + detail) if detail else ''}", flush=True)

try:
    for _ in range(80):
        try:
            if requests.get(f"{BASE}/healthz", timeout=1).ok:
                break
        except requests.RequestException:
            time.sleep(0.25)
    PW = "Correta#Cavalo9"
    requests.post(f"{B}/setup", json={"admin": {"username": "admin", "display_name": "Admin", "password": PW}})
    s = requests.Session()
    r = s.post(f"{B}/auth/login", json={"username": "admin", "password": PW})
    s.headers["X-Morfeu-CSRF"] = r.json()["csrf_token"]

    # --- sessão e cookie --------------------------------------------------------------------
    cookie = r.headers.get("set-cookie", "")
    check("cookie de sessão HttpOnly e SameSite=Strict", "HttpOnly" in cookie and "SameSite=Strict" in cookie, cookie.split(";", 1)[1].strip())
    check("assistente inicial fechado depois de concluído",
          requests.post(f"{B}/setup", json={"admin": {"username": "intruso", "display_name": "x", "password": PW}}).status_code == 409)

    s2 = requests.Session()
    r2 = s2.post(f"{B}/auth/login", json={"username": "admin", "password": PW})
    s2.headers["X-Morfeu-CSRF"] = r2.json()["csrf_token"]
    s2.post(f"{B}/auth/logout")
    check("logout invalida a sessão no servidor", s2.get(f"{B}/auth/me").status_code == 401)

    # --- enumeração de usuários (antes do limite por IP entrar) --------------------------------
    t0 = time.time(); r = requests.post(f"{B}/auth/login", json={"username": "ninguem", "password": "x"}); t1 = time.time() - t0
    t0 = time.time(); r2 = requests.post(f"{B}/auth/login", json={"username": "admin", "password": "errada"}); t2 = time.time() - t0
    check("login não revela se o usuário existe (mesma resposta, tempo parecido)",
          r.json().get("code") == r2.json().get("code") and abs(t1 - t2) < 0.25,
          f"{r.json().get('code')} {t1 * 1000:.0f} ms / {r2.json().get('code')} {t2 * 1000:.0f} ms")

    # --- força bruta --------------------------------------------------------------------------
    s.post(f"{B}/users", json={"username": "alvo", "display_name": "Alvo", "role": "viewer"})
    # O limite por IP (10 logins por minuto) pode responder 429 antes; o bloqueio aparece como
    # 423 a partir da 5ª senha errada.
    codes = [requests.post(f"{B}/auth/login", json={"username": "alvo", "password": f"errada{i}"}).status_code for i in range(6)]
    check("conta bloqueada depois de 5 senhas erradas", codes[:4] == [401] * 4 and codes[4] == 423, str(codes))

    # --- segredos -------------------------------------------------------------------------------
    PASS = "segredo-que-nao-pode-vazar-77"
    BISS = "a1b2c3d4e5f6"
    ch = s.post(f"{B}/channels", json={
        "name": "Programa", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360,
                             "fps": "30000/1001", "bitrate_kbps": 1500, "gop_frames": 30},
                   "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
                   "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2500}},
        "outputs": [{"name": "SRT", "kind": "srt", "srt": {"mode": "caller", "address": "127.0.0.1", "port": 19950,
                                                           "passphrase": {"value": PASS}}},
                    {"name": "Cifrada", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19951},
                     "biss": {"mode": "1", "key": {"value": BISS}}}]}).json()
    C = ch["id"]
    s.post(f"{B}/channels/{C}/actions/start", json={})
    time.sleep(4)
    blobs = [s.get(f"{B}/channels/{C}").text, s.get(f"{B}/channels").text, s.get(f"{B}/channels/{C}/outputs").text,
             s.get(f"{B}/config/export").text, s.get(f"{B}/audit?limit=200").text,
             s.get(f"{B}/audit/export.csv").text, s.get(f"{B}/channels/{C}/events").text]
    s.post(f"{B}/channels/{C}/actions/save-as-preset", json={"name": "P"})
    blobs.append(s.get(f"{B}/presets").text)
    leaks = [i for i, b in enumerate(blobs) if PASS in b or BISS in b]
    check("segredos não aparecem em leitura, exportação, preset, eventos ou auditoria", not leaks, str(leaks))
    r = s.post(f"{B}/channels/{C}/secrets/output:{ch['outputs'][1]['id']}.biss.key/actions/reveal")
    check("revelar a chave devolve no-store e fica auditado",
          r.ok and "no-store" in r.headers.get("cache-control", "")
          and "secret.reveal" in s.get(f"{B}/audit?limit=5").text, r.headers.get("cache-control", ""))
    time.sleep(1)
    logtext = log_path.read_text(errors="replace")
    check("segredos não aparecem no log da API nem dos workers", PASS not in logtext and BISS not in logtext)
    cfgs = list((data / "run").glob("*/config.json"))
    check("configuração do worker (com segredos) só para o dono",
          cfgs and all(oct(p.stat().st_mode)[-3:] == "600" for p in cfgs) and oct((data / "run" / C).stat().st_mode)[-3:] == "700",
          ", ".join(oct(p.stat().st_mode)[-3:] for p in cfgs))

    # --- entrada maliciosa ----------------------------------------------------------------------
    r = s.get(f"{B}/channels/..%2F..%2Fetc%2Fpasswd/thumbnail.jpg")
    check("id com ../ não lê arquivo", r.status_code in (400, 404) and "root:" not in r.text, str(r.status_code))
    r = s.post(f"{B}/channels/{C}/secrets/..%2F..%2Fmaster/actions/reveal")
    check("campo de segredo inventado recusado", r.status_code in (400, 404, 422), str(r.status_code))
    r = s.post(f"{B}/channels", data=b"{" * 100000, headers={"Content-Type": "application/json"})
    check("JSON aninhado demais recusado sem derrubar a API",
          r.status_code in (400, 413, 422) and requests.get(f"{BASE}/healthz").ok, str(r.status_code))
    r = s.post(f"{B}/channels", data=b'{"name": "' + b"x" * (12 * 1024 * 1024) + b'"}',
               headers={"Content-Type": "application/json"})
    check("corpo de 12 MB recusado", r.status_code == 413, str(r.status_code))
    r = s.post(f"{B}/channels", data=b"{ruim", headers={"Content-Type": "application/json"})
    check("erro de JSON sem detalhe interno", r.status_code in (400, 422) and "panicked" not in r.text and "/home/" not in r.text, str(r.status_code))
    svg = b'<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"/>'
    r = s.post(f"{B}/slates", files={"file": ("tela.png", io.BytesIO(svg), "image/png")}, data={"name": "x"})
    check("slate que não é PNG/JPEG de verdade é recusado", r.status_code in (400, 415, 422), str(r.status_code))
    r = s.get(f"{B}/audit?action=' OR 1=1 --")
    check("filtro com aspas não quebra a consulta", r.ok and r.json()["items"] == [], str(r.status_code))
    r = s.post(f"{B}/users", json={"username": "<script>alert(1)</script>", "display_name": "x", "role": "viewer"})
    check("login com caracteres de HTML recusado", r.status_code == 422, str(r.status_code))

    # --- SSRF no webhook ------------------------------------------------------------------------
    for url in ("http://127.0.0.1:8080/api/v1/users", "http://169.254.169.254/latest/meta-data/",
                "http://[::1]/", "http://0.0.0.0/", "http://localhost./", "file:///etc/passwd", "gopher://127.0.0.1/"):
        r = s.post(f"{B}/notification-targets", json={"kind": "webhook", "name": f"w{hash(url)}", "config": {"url": url}})
        if r.status_code == 201:
            t = s.post(f"{B}/notification-targets/{r.json()['id']}/actions/test").json()
            ok = not t.get("ok")
            detail = t.get("error", "")
        else:
            ok, detail = r.status_code == 422, f"cadastro recusado ({r.status_code})"
        check(f"webhook para {url} bloqueado", ok, detail)

    # --- WebSocket ----------------------------------------------------------------------------
    cookie_hdr = "; ".join(f"{c.name}={c.value}" for c in s.cookies)

    async def ws(origin):
        hdrs = {"Cookie": cookie_hdr}
        if origin:
            hdrs["Origin"] = origin
        try:
            async with websockets.connect(f"ws://127.0.0.1:{args.porta}/api/v1/ws", additional_headers=hdrs):
                return "aceito"
        except websockets.exceptions.InvalidStatus as e:
            return e.response.status_code

    check("WebSocket de outro site recusado", asyncio.run(ws("https://site-malicioso.example")) == 403)
    check("WebSocket do próprio painel aceito", asyncio.run(ws(f"http://127.0.0.1:{args.porta}")) == "aceito")
    async def ws_anon():
        try:
            async with websockets.connect(f"ws://127.0.0.1:{args.porta}/api/v1/ws"):
                return "aceito"
        except websockets.exceptions.InvalidStatus as e:
            return e.response.status_code

    check("WebSocket sem sessão recusado", asyncio.run(ws_anon()) == 401)

    # --- SSRF em produção: sem a emulação, o loopback também é bloqueado -------------------------
    # (em emulação ele é liberado de propósito, para as demonstrações receberem webhooks)
    pdata = Path(tempfile.mkdtemp(prefix="morfeu-sec-prod."))
    (pdata / "k").write_bytes(os.urandom(32))
    penv = dict(env, MORFEU_EMULATION="0", MORFEU_DB_PATH=str(pdata / "db"), MORFEU_LISTEN=f"127.0.0.1:{args.porta + 1}",
                MORFEU_RUN_DIR=str(pdata / "run"), MORFEU_DATA_DIR=str(pdata / "data"), MORFEU_MASTER_KEY_PATH=str(pdata / "k"))
    prod = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=penv,
                            stdout=open(pdata / "log", "w"), stderr=subprocess.STDOUT)
    try:
        PB = f"http://127.0.0.1:{args.porta + 1}/api/v1"
        for _ in range(80):
            try:
                if requests.get(f"http://127.0.0.1:{args.porta + 1}/healthz", timeout=1).ok:
                    break
            except requests.RequestException:
                time.sleep(0.25)
        requests.post(f"{PB}/setup", json={"admin": {"username": "admin", "display_name": "A", "password": PW}})
        ps = requests.Session()
        ps.headers["X-Morfeu-CSRF"] = ps.post(f"{PB}/auth/login", json={"username": "admin", "password": PW}).json()["csrf_token"]
        for url in (f"http://127.0.0.1:{args.porta}/healthz", "http://localhost/", "http://[::ffff:127.0.0.1]/"):
            r = ps.post(f"{PB}/notification-targets", json={"kind": "webhook", "name": f"p{hash(url)}", "config": {"url": url}})
            if r.status_code == 201:
                t = ps.post(f"{PB}/notification-targets/{r.json()['id']}/actions/test").json()
                check(f"produção: webhook para {url} bloqueado", "bloqueado" in t.get("error", ""), t.get("error", ""))
            else:
                check(f"produção: webhook para {url} bloqueado", r.status_code == 422, f"cadastro recusado ({r.status_code})")
    finally:
        prod.terminate()
        prod.wait(timeout=20)

    # --- auditoria íntegra depois de tudo -------------------------------------------------------
    v = s.get(f"{B}/audit/verify").json()
    check("cadeia da auditoria íntegra", v.get("ok") is True, json.dumps(v))
finally:
    api.terminate()
    api.wait(timeout=20)

bad = [r for r in results if not r[1]]
print(f"\n{len(results) - len(bad)} de {len(results)} verificações OK")
sys.exit(1 if bad else 0)
