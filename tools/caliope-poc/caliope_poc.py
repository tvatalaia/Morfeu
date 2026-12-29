#!/usr/bin/env python3
"""Calíope — prova de conceito de closed caption automático sobre o sinal do Morfeu.

Lê o áudio de um TS (a saída UDP de um canal do Morfeu, ou qualquer endereço que o
ffmpeg abra), reconhece a fala em português com o faster-whisper (Whisper na GPU) e mostra
a legenda como ela apareceria na TV: linhas de até 32 caracteres, rolando (estilo CEA-608).
Grava também um arquivo .srt com a hora de cada legenda e, no fim, um resumo de atraso.

Serve para avaliar, no sinal real, a qualidade do reconhecimento e o atraso antes de
integrar a legenda automática ao Morfeu (que já sabe embutir 608/708 e gerar WebVTT).

Uso (no servidor, com a saída UDP do canal em 127.0.0.1:6000):
    python3 caliope_poc.py udp://127.0.0.1:6000
    python3 caliope_poc.py udp://127.0.0.1:6000 --model small --device cpu   (sem GPU)
    python3 caliope_poc.py udp://127.0.0.1:6000 --dry-run                    (só o corte do áudio)
"""

from __future__ import annotations

import argparse
import datetime as dt
import shutil
import statistics
import subprocess
import sys
import textwrap
import time
from dataclasses import dataclass, field

import numpy as np

RATE = 16_000  # o Whisper trabalha com 16 kHz mono
FRAME = 480  # 30 ms
COLS = 32  # largura de uma linha de legenda 608
ROWS = 3  # linhas visíveis no roll-up


@dataclass
class Segment:
    """Um trecho de fala para reconhecer."""

    start_wall: float  # hora (time.time) do início do trecho no sinal
    audio: np.ndarray
    cut_wall: float  # quando o trecho fechou


@dataclass
class Stats:
    latencies: list[float] = field(default_factory=list)  # fim do trecho até a legenda
    total_delay: list[float] = field(default_factory=list)  # início da fala até a legenda
    rtf: list[float] = field(default_factory=list)  # tempo de processamento / duração
    words: int = 0


def ffmpeg_reader(src: str) -> subprocess.Popen:
    """Áudio do TS em PCM 16 kHz mono, sem vídeo."""
    if not shutil.which("ffmpeg"):
        sys.exit("ffmpeg não encontrado: sudo apt install ffmpeg")
    if src.startswith("udp://") and "?" not in src:
        src += "?fifo_size=1000000&overrun_nonfatal=1"
    cmd = [
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin",
        "-i", src, "-vn", "-map", "0:a:0", "-ac", "1", "-ar", str(RATE),
        "-f", "s16le", "-",
    ]
    return subprocess.Popen(cmd, stdout=subprocess.PIPE)


def segments(proc: subprocess.Popen, silence_db: float, min_s: float, max_s: float,
             pause_ms: int):
    """Corta o áudio em trechos: fecha numa pausa depois de `min_s` ou ao chegar em `max_s`
    (fala contínua, música), para o atraso nunca passar de `max_s` + processamento."""
    assert proc.stdout is not None
    frames: list[np.ndarray] = []
    start = None
    quiet = 0
    pause_frames = max(1, pause_ms // 30)
    while True:
        raw = proc.stdout.read(FRAME * 2)
        if not raw or len(raw) < FRAME * 2:
            break
        x = np.frombuffer(raw, dtype=np.int16).astype(np.float32) / 32768.0
        rms = float(np.sqrt(np.mean(x * x)) + 1e-9)
        db = 20 * np.log10(rms)
        now = time.time()
        speech = db > silence_db
        if start is None:
            if not speech:
                continue  # silêncio antes da fala: descarta
            start = now - FRAME / RATE
        frames.append(x)
        quiet = 0 if speech else quiet + 1
        dur = len(frames) * FRAME / RATE
        if (dur >= min_s and quiet >= pause_frames) or dur >= max_s:
            yield Segment(start, np.concatenate(frames), now)
            frames, start, quiet = [], None, 0
    if frames and start is not None:
        yield Segment(start, np.concatenate(frames), time.time())


class RollUp:
    """Mostra a legenda como na TV: 3 linhas de 32 caracteres que sobem."""

    def __init__(self) -> None:
        self.lines: list[str] = []

    def add(self, text: str) -> None:
        self.lines += textwrap.wrap(text.upper(), COLS) or []
        self.lines = self.lines[-ROWS:]
        box = "+" + "-" * (COLS + 2) + "+"
        print(box)
        for i in range(ROWS):
            line = self.lines[i] if i < len(self.lines) else ""
            print(f"| {line:<{COLS}} |")
        print(box, flush=True)


def srt_time(s: float) -> str:
    ms = int(round(s * 1000))
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    sec, ms = divmod(ms, 1000)
    return f"{h:02}:{m:02}:{sec:02},{ms:03}"


def main() -> None:
    ap = argparse.ArgumentParser(description="Closed caption automático (prova de conceito)")
    ap.add_argument("source", help="ex.: udp://127.0.0.1:6000, srt://IP:PORTA, arquivo.ts")
    ap.add_argument("--model", default="large-v3-turbo",
                    help="modelo do Whisper (large-v3-turbo, large-v3, medium, small)")
    ap.add_argument("--device", default="cuda", choices=["cuda", "cpu"])
    ap.add_argument("--compute", default=None, help="float16 (GPU) ou int8 (CPU)")
    ap.add_argument("--max", type=float, default=4.0, help="trecho máximo em segundos")
    ap.add_argument("--min", type=float, default=1.2, help="trecho mínimo em segundos")
    ap.add_argument("--pause", type=int, default=350, help="pausa que fecha o trecho (ms)")
    ap.add_argument("--silence", type=float, default=-45.0, help="abaixo disso é silêncio (dBFS)")
    ap.add_argument("--srt", default=None, help="arquivo .srt de saída")
    ap.add_argument("--dry-run", action="store_true", help="só corta o áudio, sem reconhecer")
    a = ap.parse_args()

    model = None
    if not a.dry_run:
        try:
            from faster_whisper import WhisperModel
        except ImportError:
            sys.exit("faster-whisper não instalado: pip install faster-whisper")
        compute = a.compute or ("float16" if a.device == "cuda" else "int8")
        print(f"Carregando o modelo {a.model} ({a.device}, {compute})...", flush=True)
        t = time.time()
        model = WhisperModel(a.model, device=a.device, compute_type=compute)
        print(f"Modelo pronto em {time.time() - t:.1f} s. Ouvindo {a.source}", flush=True)

    out_path = a.srt or dt.datetime.now().strftime("caliope-%Y%m%d-%H%M%S.srt")
    out = open(out_path, "w", encoding="utf-8")
    t0 = time.time()
    proc = ffmpeg_reader(a.source)
    roll = RollUp()
    st = Stats()
    prompt = ""
    n = 0
    try:
        for seg in segments(proc, a.silence, a.min, a.max, a.pause):
            dur = len(seg.audio) / RATE
            if model is None:
                print(f"[trecho] {dur:.2f} s", flush=True)
                continue
            t = time.time()
            parts, _ = model.transcribe(
                seg.audio,
                language="pt",
                beam_size=1,
                temperature=0.0,
                condition_on_previous_text=False,
                initial_prompt=prompt[-200:] or None,
                vad_filter=False,
                no_speech_threshold=0.6,
            )
            text = " ".join(p.text.strip() for p in parts).strip()
            done = time.time()
            if not text:
                continue
            proc_s = done - t
            st.rtf.append(proc_s / max(dur, 0.1))
            st.latencies.append(done - seg.cut_wall)
            st.total_delay.append(done - seg.start_wall)
            st.words += len(text.split())
            prompt = (prompt + " " + text)[-400:]
            roll.add(text)
            print(f"  atraso {done - seg.start_wall:.1f} s desde o início da fala · "
                  f"processamento {proc_s:.2f} s para {dur:.1f} s de áudio", flush=True)
            n += 1
            out.write(f"{n}\n{srt_time(seg.start_wall - t0)} --> "
                      f"{srt_time(seg.cut_wall - t0)}\n{text}\n\n")
            out.flush()
    except KeyboardInterrupt:
        pass
    finally:
        proc.terminate()
        out.close()
    if st.total_delay:
        print("\nResumo")
        print(f"  legendas: {n}, palavras: {st.words}")
        print(f"  atraso desde o início da fala: média {statistics.mean(st.total_delay):.1f} s, "
              f"máximo {max(st.total_delay):.1f} s")
        print(f"  processamento / duração do áudio: média {statistics.mean(st.rtf):.2f} "
              f"(abaixo de 1 = acompanha o ao vivo)")
        print(f"  legenda gravada em {out_path}")


if __name__ == "__main__":
    main()
