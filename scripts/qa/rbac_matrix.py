#!/usr/bin/env python3
"""Matriz de permissões contra a API de verdade (Fase 5, auditoria de segurança).

Sobe a API em emulação, cria um usuário de cada perfil e um token de integração, e chama
cada rota com cada um, sem sessão e sem o cabeçalho CSRF. Confere contra a tabela de
perfis do API_SPEC.md (letras A E O V I):

  * perfil fora da tabela   -> 403
  * perfil na tabela        -> qualquer coisa menos 401 e 403 (o corpo vai de propósito
                               inválido, então 400/404/409/412/422 são esperados)
  * sem sessão              -> 401 (menos as rotas públicas)
  * sessão sem CSRF         -> 403 em toda escrita

Uso: scripts/qa/rbac_matrix.py [--porta 18099]  (binários de depuração já compilados)
"""
import argparse, json, os, subprocess, sys, tempfile, time
from pathlib import Path

import requests

ROOT = Path(__file__).resolve().parents[2]
ap = argparse.ArgumentParser()
ap.add_argument("--porta", type=int, default=18099)
args = ap.parse_args()
data = Path(tempfile.mkdtemp(prefix="morfeu-rbac."))
(data / "master.key").write_bytes(os.urandom(32))
BASE = f"http://127.0.0.1:{args.porta}"
B = f"{BASE}/api/v1"
env = dict(os.environ, MORFEU_DB_PATH=str(data / "db"), MORFEU_LISTEN=f"127.0.0.1:{args.porta}",
           MORFEU_INSECURE_COOKIE="1", MORFEU_EMULATION="1",
           MORFEU_WORKER_BIN=str(ROOT / "target/debug/morfeu-worker"), MORFEU_RUN_DIR=str(data / "run"),
           MORFEU_DATA_DIR=str(data / "data"), MORFEU_MASTER_KEY_PATH=str(data / "master.key"),
           MORFEU_LOG="warn")
api = subprocess.Popen([str(ROOT / "target/debug/morfeu-api")], env=env,
                       stdout=open(data / "api.log", "w"), stderr=subprocess.STDOUT)
try:
    for _ in range(80):
        try:
            if requests.get(f"{BASE}/healthz", timeout=1).ok:
                break
        except requests.RequestException:
            time.sleep(0.25)

    PW = "Correta#Cavalo9"
    requests.post(f"{B}/setup", json={"admin": {"username": "admin", "display_name": "Admin", "password": PW}})

    def login(user, pw):
        s = requests.Session()
        r = s.post(f"{B}/auth/login", json={"username": user, "password": pw})
        assert r.ok, r.text
        s.headers["X-Morfeu-CSRF"] = r.json()["csrf_token"]
        return s

    adm = login("admin", PW)
    sessions = {"A": adm}
    for letter, role in (("E", "engineering"), ("O", "operator"), ("V", "viewer")):
        r = adm.post(f"{B}/users", json={"username": role, "display_name": role, "role": role})
        assert r.status_code == 201, r.text
        tmp = r.json()["temporary_password"]
        s = login(role, tmp)
        r = s.post(f"{B}/auth/password", json={"current_password": tmp, "new_password": PW + letter + "x"})
        assert r.ok, r.text
        sessions[letter] = login(role, PW + letter + "x")
    r = adm.post(f"{B}/tokens", json={"name": "automacao", "role": "integration", "permissions": ["channel.read"]})
    assert r.status_code == 201, r.text
    tok = requests.Session()
    tok.headers["Authorization"] = f"Bearer {r.json()['token']}"
    sessions["I"] = tok

    # objetos reais, para a resposta não ser 404 antes da checagem de permissão
    ch = adm.post(f"{B}/channels", json={
        "name": "Programa", "type": "encoder", "input": {"kind": "sdi", "sdi_port_id": "decklink:0:0"},
        "config": {"video": {"codec": "h264", "profile": "high", "width": 640, "height": 360,
                             "fps": "30000/1001", "bitrate_kbps": 1500, "gop_frames": 30},
                   "audio": [{"pairs": [1], "codec": "aac_lc", "bitrate_kbps": 128, "lang": "por", "pid": 258}],
                   "ts": {"service_id": 1, "pmt_pid": 256, "pcr_pid": 257, "video_pid": 257, "mux_rate_kbps": 2500}},
        "outputs": [{"name": "Mux", "kind": "udp", "udp": {"address": "127.0.0.1", "port": 19901},
                     "biss": {"mode": "1", "key": {"value": "0123456789ab"}}}]}).json()
    C, O = ch["id"], ch["outputs"][0]["id"]
    P = adm.post(f"{B}/channels/{C}/actions/save-as-preset", json={"name": "P1"}).json()["id"]
    # alvos descartáveis: resetar a senha de um perfil de teste derrubaria a sessão dele
    U = adm.post(f"{B}/users", json={"username": "descartavel", "display_name": "d", "role": "viewer"}).json()["user"]["id"]
    T = adm.post(f"{B}/tokens", json={"name": "descartavel", "role": "viewer"}).json()["id"]
    NT = adm.post(f"{B}/notification-targets", json={"kind": "webhook", "name": "w",
                  "config": {"url": "https://example.com/x"}}).json()["id"]

    ALL = set("AEOVI")
    HUMAN = set("AEOV")
    # (método, caminho, perfis com acesso). Corpo vazio de propósito.
    routes = [
        ("GET", "/auth/me", HUMAN),
        ("GET", "/users", {"A"}), ("POST", "/users", {"A"}),
        ("GET", f"/users/{U}", {"A"}), ("PATCH", f"/users/{U}", {"A"}),
        ("POST", f"/users/{U}/actions/unlock", {"A"}), ("POST", f"/users/{U}/actions/reset-password", {"A"}),
        ("DELETE", f"/users/{U}", {"A"}),
        ("GET", "/tokens", {"A"}), ("POST", "/tokens", {"A"}), ("DELETE", f"/tokens/{T}", {"A"}),
        # leitura operacional pelo token de integração: documentada (SECURITY_AUDIT S9)
        ("GET", "/system/hardware", ALL), ("GET", "/system/health", ALL),
        ("GET", "/system/health/history?metric=cpu_pct", ALL), ("GET", "/system/capacity", ALL),
        ("GET", "/system/network", {"A", "E"}), ("PATCH", "/system/network", {"A"}),
        # /settings e PUT /channels/{id}/input não existem (SECURITY_AUDIT S10)
        ("GET", "/channels", ALL), ("POST", "/channels", {"A", "E"}), ("POST", "/channels/validate", {"A", "E"}),
        ("GET", f"/channels/{C}", ALL), ("PATCH", f"/channels/{C}", {"A", "E"}),
        ("DELETE", f"/channels/{C}", {"A", "E"}),
        ("GET", f"/channels/{C}/status", ALL),
        ("POST", f"/channels/{C}/actions/start", {"A", "E", "O"}),  # I só com channel.start_stop
        ("POST", f"/channels/{C}/actions/stop", {"A", "E", "O"}),
        ("POST", f"/channels/{C}/actions/restart", {"A", "E", "O"}),
        ("POST", f"/channels/{C}/actions/apply", {"A", "E"}),
        ("GET", f"/channels/{C}/events", HUMAN | {"I"}),
        ("POST", f"/channels/{C}/secrets/output:{O}.biss.key/actions/reveal", {"A", "E"}),
        ("GET", f"/channels/{C}/outputs", ALL), ("POST", f"/channels/{C}/outputs", {"A", "E"}),
        ("PATCH", f"/channels/{C}/outputs/{O}", {"A", "E"}), ("DELETE", f"/channels/{C}/outputs/{O}", {"A", "E"}),
        ("POST", f"/channels/{C}/outputs/{O}/actions/disable", {"A", "E", "O"}),
        ("POST", f"/channels/{C}/splices", {"A", "E", "O"}),  # I só com channel.splice
        ("GET", f"/channels/{C}/splices/current", ALL),
        ("GET", "/muxes", ALL), ("POST", "/muxes", {"A", "E"}),
        ("GET", "/presets", ALL), ("POST", "/presets", {"A", "E"}),
        ("GET", f"/presets/{P}", ALL), ("PATCH", f"/presets/{P}", {"A", "E"}), ("DELETE", f"/presets/{P}", {"A", "E"}),
        ("POST", f"/channels/{C}/actions/save-as-preset", {"A", "E"}),
        ("GET", "/slates", ALL), ("POST", "/slates", {"A", "E"}),
        ("GET", "/alarms/active", ALL), ("GET", "/alarms/history", ALL),
        ("POST", "/alarms/naoexiste/actions/ack", {"A", "E", "O"}),
        ("GET", "/alarm-definitions", ALL), ("PATCH", "/alarm-definitions/SEM_ENTRADA", {"A", "E"}),
        ("GET", "/notification-targets", {"A"}), ("POST", "/notification-targets", {"A"}),
        ("PATCH", f"/notification-targets/{NT}", {"A"}), ("POST", f"/notification-targets/{NT}/actions/test", {"A"}),
        ("DELETE", f"/notification-targets/{NT}", {"A"}),
        ("GET", "/audit", {"A"}), ("GET", "/audit/export.csv", {"A"}), ("GET", "/audit/verify", {"A"}),
        ("GET", "/config/export", {"A", "E"}), ("POST", "/config/import?dry_run=true", {"A"}),
    ]
    PUBLIC = {("GET", "/setup"), ("POST", "/auth/login")}

    def call(sess, method, path, csrf=True):
        headers = {"If-Match": '"999"'}
        if not csrf:
            headers["X-Morfeu-CSRF"] = ""
        body = None if method in ("GET", "DELETE") else {"_": 1}
        r = (sess or requests).request(method, B + path, json=body, headers=headers, timeout=10)
        # 422 do leitor de JSON (campo "body") acontece antes da checagem de permissão:
        # nada é executado, mas fica anotado à parte
        # upload multipart lido antes da permissão (SECURITY_AUDIT S7): mesma coisa
        if r.status_code == 400 and path == "/slates" and method == "POST":
            return "422-corpo"
        if r.status_code == 422:
            try:
                if r.json()["errors"][0]["field"] == "body":
                    return "422-corpo"
            except (ValueError, KeyError, IndexError):
                pass
        return r.status_code

    problems, checked, pre_auth = [], 0, set()
    # papéis: as escritas que dão certo ficam por último, para não apagar o que os outros testam
    for method, path, allowed in sorted(routes, key=lambda r: r[0] == "DELETE"):
        for letter in "VOIEA":
            if letter == "I" and path == "/auth/me":
                continue
            code = call(sessions[letter], method, path)
            checked += 1
            if code == "422-corpo":
                pre_auth.add(f"{method} {path.split('?')[0]}")
                continue
            ok = code == 403 if letter not in allowed else code not in (401, 403)
            if not ok:
                problems.append(f"{method} {path} perfil {letter}: {code} (esperado {'403' if letter not in allowed else 'acesso'})")
        if (method, path.split("?")[0]) not in PUBLIC:
            code = call(None, method, path)
            checked += 1
            if code not in (401, "422-corpo"):
                problems.append(f"{method} {path} sem sessão: {code} (esperado 401)")
        if method != "GET":
            sess = requests.Session()
            sess.cookies.update(adm.cookies)
            code = call(sess, method, path, csrf=False)
            checked += 1
            if code not in (403, "422-corpo"):
                problems.append(f"{method} {path} sessão sem CSRF: {code} (esperado 403)")

    # o token de integração com channel.read não liga canal nem dispara break
    print(json.dumps({"verificacoes": checked, "problemas": problems,
                      "corpo_validado_antes_da_permissao": sorted(pre_auth)}, indent=2, ensure_ascii=False))
    sys.exit(1 if problems else 0)
finally:
    api.terminate()
    api.wait(timeout=20)
