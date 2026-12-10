#!/usr/bin/env python3
"""Confere o Cargo.lock contra a base RustSec (sem compilar o cargo-audit).

Uso: scripts/qa/rustsec_check.py <pasta do advisory-db> [Cargo.lock]
Mostra cada aviso que atinge uma versão travada: vulnerabilidade, sem manutenção
(unmaintained) ou retirada (yanked/unsound), e se há versão corrigida.
Sai com 1 se houver aviso fora da lista ACEITOS (decididos em SECURITY_AUDIT.md), para a CI.
"""
import re, sys, tomllib
from pathlib import Path

db = Path(sys.argv[1])
lock = tomllib.loads(Path(sys.argv[2] if len(sys.argv) > 2 else "Cargo.lock").read_text())
pkgs = {}
for p in lock["package"]:
    pkgs.setdefault(p["name"], set()).add(p["version"])

def parse(v):
    v = v.split("+")[0]
    main, _, pre = v.partition("-")
    nums = [int(x) for x in (main.split(".") + ["0", "0"])[:3]]
    return (nums, 0 if pre else 1, pre)

def cmp(a, b):
    a, b = parse(a), parse(b)
    return (a > b) - (a < b)

def satisfies(ver, req):
    """Requisitos estilo semver do RustSec: '>= 1.2.3', '< 2', '^1.2', '>= 1, < 1.4'."""
    for part in req.split(","):
        part = part.strip()
        m = re.match(r"(>=|<=|>|<|=|\^|~)?\s*([0-9][0-9A-Za-z.\-+]*)", part)
        if not m:
            return False
        op, v = m.group(1) or "^", m.group(2)
        c = cmp(ver, v)
        if op == ">=" and c < 0: return False
        if op == ">" and c <= 0: return False
        if op == "<=" and c > 0: return False
        if op == "<" and c >= 0: return False
        if op == "=" and c != 0: return False
        if op in ("^", "~"):
            base = parse(v)[0]
            if c < 0: return False
            vv = parse(ver)[0]
            if op == "^":
                k = next((i for i, x in enumerate(base) if x != 0), 2)
                if vv[: k + 1] != base[: k + 1]: return False
            elif vv[:2] != base[:2]: return False
    return True

# avisos já avaliados e aceitos (SECURITY_AUDIT.md S13): só em tempo de compilação/macro,
# trazidos pelo gstreamer-rs
ACEITOS = {"RUSTSEC-2026-0543", "RUSTSEC-2024-0436"}

found = []
for f in (db / "crates").glob("*/*.md"):
    name = f.parent.name
    if name not in pkgs:
        continue
    text = f.read_text()
    front = text.split("```toml", 1)[1].split("```", 1)[0]
    adv = tomllib.loads(front)
    info = adv.get("advisory", {})
    if info.get("withdrawn"):
        continue
    vers = adv.get("versions", {})
    patched = vers.get("patched", [])
    unaffected = vers.get("unaffected", [])
    for ver in pkgs[name]:
        if any(satisfies(ver, r) for r in patched + unaffected):
            continue
        title = text.split("```", 2)[2].strip().splitlines()[0].lstrip("# ").strip()
        found.append((info.get("informational") or "vulnerability", name, ver, info.get("id"), title, patched))

for kind, name, ver, aid, title, patched in sorted(found):
    print(f"{kind:13} {name} {ver}  {aid}  {title}  | corrigido em: {', '.join(patched) or 'nenhuma'}")
novos = [f for f in found if f[3] not in ACEITOS]
print(f"{len(pkgs)} crates conferidos; {len(found)} avisos ({len(found) - len(novos)} já aceitos)")
sys.exit(1 if novos else 0)
