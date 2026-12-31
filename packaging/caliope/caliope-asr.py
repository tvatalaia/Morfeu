#!/usr/bin/env python3
"""Calíope: motor da legenda automática do Morfeu.

O canal (morfeu-worker) manda o áudio pela entrada padrão (PCM 16 kHz, mono, S16LE) e lê
as frases pela saída padrão, uma linha JSON por evento:

    {"type": "ready", "model": "medium"}
    {"type": "text", "text": "...", "latency_ms": 2100, "rtf": 0.6, "dropped_s": 0.0}
    {"type": "log", "message": "..."}

O áudio é cortado nas pausas da fala (energia), com trecho de no máximo --max segundos,
e cada trecho vai para o faster-whisper. Se o reconhecimento não acompanhar o ao vivo, os
trechos mais antigos são descartados (o atraso da legenda fica limitado) e o descarte é
contado em `dropped_s`.

Vocabulário da emissora (`--vocab`, JSON gravado pelo painel e relido quando muda):
    {"terms": ["Aracaju", "Atalaia", ...], "fixes": [["ara caju", "Aracaju"], ...]}
"""
from __future__ import annotations

import argparse
import json
import os
import queue
import re
import sys
import threading
import time

import numpy as np

RATE = 16000
FRAME = 480  # 30 ms


def emit(**kw) -> None:
    sys.stdout.write(json.dumps(kw, ensure_ascii=False) + "\n")
    sys.stdout.flush()


class Vocab:
    """Termos (vão como contexto e palavras-chave para o reconhecimento) e correções
    (trocadas no texto pronto). Relê o arquivo quando ele muda."""

    def __init__(self, path: str | None) -> None:
        self.path = path
        self.mtime = None
        self.terms: list[str] = []
        self.fixes: list[tuple[re.Pattern, str]] = []
        self.reload()

    def reload(self) -> None:
        if not self.path:
            return
        try:
            m = os.path.getmtime(self.path)
        except OSError:
            return
        if m == self.mtime:
            return
        self.mtime = m
        try:
            with open(self.path, encoding="utf-8") as f:
                d = json.load(f)
        except (OSError, ValueError) as e:
            emit(type="log", message=f"vocabulário ilegível: {e}")
            return
        self.terms = [t.strip() for t in d.get("terms", []) if str(t).strip()][:200]
        self.fixes = []
        for wrong, right in d.get("fixes", []):
            wrong = str(wrong).strip()
            if wrong:
                self.fixes.append(
                    (re.compile(r"\b" + re.escape(wrong) + r"\b", re.IGNORECASE), str(right))
                )
        emit(type="log", message=f"vocabulário: {len(self.terms)} termos, {len(self.fixes)} correções")

    def fix(self, text: str) -> str:
        for pat, right in self.fixes:
            text = pat.sub(right, text)
        return text


def reader(q: queue.Queue, stop: threading.Event) -> None:
    """Entrada padrão → quadros de 30 ms com o instante de chegada."""
    stdin = sys.stdin.buffer
    while not stop.is_set():
        raw = stdin.read(FRAME * 2)
        if not raw or len(raw) < FRAME * 2:
            break
        q.put((time.time(), raw))
    stop.set()
    q.put(None)


# Arquivos de um modelo do faster-whisper; um dos vocabulários basta.
MODEL_FILES = ["config.json", "model.bin", "tokenizer.json"]
OPTIONAL_FILES = ["preprocessor_config.json"]
VOCAB_FILES = ["vocabulary.txt", "vocabulary.json"]


def local_model(models_dir: str | None, name: str) -> str | None:
    """Pasta do modelo baixado pelo `--download`, se estiver completa."""
    if not models_dir:
        return None
    d = os.path.join(models_dir, name)
    ok = all(os.path.isfile(os.path.join(d, f)) for f in MODEL_FILES) and any(
        os.path.isfile(os.path.join(d, f)) for f in VOCAB_FILES
    )
    return d if ok else None


def download(name: str, models_dir: str) -> int:
    """Baixa arquivo por arquivo (não usa a listagem da API do Hugging Face, que limita
    pedidos sem conta com o erro 429) e espera e tenta de novo quando o site pede calma.
    Com HF_TOKEN no ambiente, usa a conta (limite bem maior)."""
    from huggingface_hub import hf_hub_download
    from huggingface_hub.errors import EntryNotFoundError, HfHubHTTPError

    try:
        from faster_whisper.utils import _MODELS
    except ImportError:
        _MODELS = {}
    repo = _MODELS.get(name, name if "/" in name else f"Systran/faster-whisper-{name}")
    dest = os.path.join(models_dir, name)
    os.makedirs(dest, exist_ok=True)
    token = os.environ.get("HF_TOKEN") or None

    def fetch(fname: str) -> bool:
        waits = [30, 60, 120, 240, 300]
        while True:
            try:
                hf_hub_download(repo, fname, local_dir=dest, token=token)
                return True
            except EntryNotFoundError:
                return False
            except HfHubHTTPError as e:
                code = getattr(getattr(e, "response", None), "status_code", None)
                if code == 404:
                    return False
                if code == 429 and waits:
                    w = waits.pop(0)
                    print(f"o Hugging Face pediu para esperar (429); nova tentativa em {w} s...",
                          flush=True)
                    time.sleep(w)
                    continue
                raise

    print(f"baixando {repo} para {dest}", flush=True)
    for f in MODEL_FILES:
        print(f"  {f}...", flush=True)
        if not fetch(f):
            print(f"arquivo {f} não existe em {repo}", file=sys.stderr)
            return 1
    for f in OPTIONAL_FILES:
        fetch(f)
    if not any(fetch(f) for f in VOCAB_FILES):
        print(f"{repo} não tem arquivo de vocabulário", file=sys.stderr)
        return 1
    print("modelo baixado", flush=True)
    return 0


def main() -> None:
    ap = argparse.ArgumentParser(description="Motor da legenda automática do Morfeu")
    ap.add_argument("--model", default="medium")
    ap.add_argument("--device", default="cpu", choices=["cpu", "cuda"])
    ap.add_argument("--compute", default=None, help="int8 (processador) ou float16 (GPU)")
    ap.add_argument("--threads", type=int, default=0, help="núcleos do processador (0 = todos)")
    ap.add_argument("--models-dir", default=None, help="onde ficam os modelos baixados")
    ap.add_argument("--vocab", default=None, help="arquivo JSON do vocabulário")
    ap.add_argument("--language", default="pt")
    ap.add_argument("--max", type=float, default=4.0, help="trecho máximo (s)")
    ap.add_argument("--min", type=float, default=1.2, help="trecho mínimo (s)")
    ap.add_argument("--pause", type=int, default=350, help="pausa que fecha o trecho (ms)")
    ap.add_argument("--silence", type=float, default=-45.0, help="silêncio abaixo de (dBFS)")
    ap.add_argument("--max-delay", type=float, default=6.0,
                    help="atraso máximo do áudio na fila antes de descartar (s)")
    ap.add_argument("--download", action="store_true",
                    help="só baixa o modelo para --models-dir e sai (morfeuctl legenda instalar)")
    a = ap.parse_args()

    if a.download:
        if not a.models_dir:
            print("--download precisa de --models-dir", file=sys.stderr)
            sys.exit(2)
        sys.exit(download(a.model, a.models_dir))

    try:
        from faster_whisper import WhisperModel
    except ImportError:
        print("faster-whisper não instalado: sudo morfeuctl legenda instalar", file=sys.stderr)
        sys.exit(3)
    compute = a.compute or ("float16" if a.device == "cuda" else "int8")
    t = time.time()
    path = local_model(a.models_dir, a.model) or a.model
    model = WhisperModel(path, device=a.device, compute_type=compute,
                         cpu_threads=a.threads, download_root=a.models_dir)
    emit(type="log", message=f"modelo {a.model} ({a.device}, {compute}) pronto em {time.time() - t:.1f} s")
    vocab = Vocab(a.vocab)
    emit(type="ready", model=a.model)

    q: queue.Queue = queue.Queue()
    stop = threading.Event()
    threading.Thread(target=reader, args=(q, stop), daemon=True).start()

    frames: list[np.ndarray] = []
    start_wall = None
    quiet = 0
    pause_frames = max(1, a.pause // 30)
    dropped = 0.0
    prompt = ""
    last_vocab_check = time.time()
    while True:
        item = q.get()
        if item is None:
            break
        arrived, raw = item
        # atrasado demais: descarta o áudio velho para a legenda não ficar para trás
        lag = time.time() - arrived
        if lag > a.max_delay and start_wall is None:
            dropped += FRAME / RATE
            continue
        x = np.frombuffer(raw, dtype=np.int16).astype(np.float32) / 32768.0
        db = 20 * np.log10(float(np.sqrt(np.mean(x * x)) + 1e-9))
        speech = db > a.silence
        if start_wall is None:
            if not speech:
                continue
            start_wall = arrived - FRAME / RATE
        frames.append(x)
        quiet = 0 if speech else quiet + 1
        dur = len(frames) * FRAME / RATE
        if not ((dur >= a.min and quiet >= pause_frames) or dur >= a.max):
            continue
        audio = np.concatenate(frames)
        cut_wall = arrived
        frames, start_wall, quiet = [], None, 0
        if time.time() - last_vocab_check > 5:
            vocab.reload()
            last_vocab_check = time.time()
        context = " ".join(vocab.terms)[:200]
        ptxt = (context + " " + prompt[-200:]).strip() or None
        t = time.time()
        kw = dict(language=a.language, beam_size=1, temperature=0.0,
                  condition_on_previous_text=False, initial_prompt=ptxt,
                  vad_filter=False, no_speech_threshold=0.6)
        if vocab.terms:
            kw["hotwords"] = ", ".join(vocab.terms)[:400]
        try:
            parts, _ = model.transcribe(audio, **kw)
        except TypeError:
            kw.pop("hotwords", None)  # faster-whisper antigo
            parts, _ = model.transcribe(audio, **kw)
        text = " ".join(p.text.strip() for p in parts).strip()
        done = time.time()
        if not text:
            continue
        text = vocab.fix(text)
        prompt = (prompt + " " + text)[-400:]
        emit(type="text", text=text, latency_ms=int((done - cut_wall) * 1000),
             rtf=round((done - t) / max(dur, 0.1), 2), dropped_s=round(dropped, 1))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
