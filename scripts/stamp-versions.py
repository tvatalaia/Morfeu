#!/usr/bin/env python3
"""Gera o versoes.json do pacote (menu Melhorias): a lista de versões com as melhorias (packaging/versoes.json)
e o número de cada uma.

Uso: scripts/stamp-versions.py <versão sendo gerada> <saída>

A entrada sem "versao" recebe a da primeira tag v* do GitHub que contém o commit em que
ela entrou no arquivo; se nenhuma tag contém (ainda não publicada), recebe a versão que
está sendo gerada.
"""
import json
import subprocess
import sys

SRC = "packaging/versoes.json"


def git(*args):
    r = subprocess.run(["git", *args], capture_output=True, text=True, check=False)
    return r.stdout.strip() if r.returncode == 0 else ""


def version_key(v):
    # 0.1.0+88.gf57167f -> (0, 1, 0, 88)
    base, _, rest = v.partition("+")
    nums = [int(x) for x in base.split(".") if x.isdigit()]
    count = rest.split(".")[0]
    return (*nums, int(count) if count.isdigit() else 0)


def first_release(entry_id):
    commits = git("log", "--format=%H", "--reverse", "-S", f'"id": "{entry_id}"', "--", SRC).split()
    if not commits:
        return None
    tags = [t[1:] for t in git("tag", "--contains", commits[0], "--list", "v*").split()]
    return min(tags, key=version_key) if tags else None


def main():
    building, out = sys.argv[1], sys.argv[2]
    with open(SRC, encoding="utf-8") as f:
        doc = json.load(f)
    versions = []
    for e in doc["versoes"]:
        e = {k: v for k, v in e.items() if not k.startswith("_")}
        if not e.get("versao"):
            e["versao"] = first_release(e["id"]) or building
        versions.append(e)
    with open(out, "w", encoding="utf-8") as f:
        json.dump({"instalada": building, "versoes": versions}, f, ensure_ascii=False, indent=1)


if __name__ == "__main__":
    main()
