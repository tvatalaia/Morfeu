#!/usr/bin/env python3
"""Verificador simplificado de TR 101 290 (prioridades 1 e 2) para arquivos MPEG-TS.

Uso: python3 -I scripts/tr101290.py arquivo.ts [--json]

Indicadores implementados (ETSI TR 101 290, §5.2.1 e §5.2.2):
  P1  1.1 TS_sync_loss       byte de sincronismo 0x47 ausente
      1.3 PAT_error          PAT ausente por mais de 0,5 s, table_id errado ou scrambled
      1.4 Continuity_count   contador de continuidade fora de sequência
      1.5 PMT_error          PMT ausente por mais de 0,5 s
      1.6 PID_error          PID referenciado na PMT sem pacotes por mais de 5 s (padrão)
  P2  2.1 Transport_error    bit TEI ligado
      2.2 CRC_error          CRC32 inválido em PAT ou PMT
      2.3 PCR_repetition     intervalo entre PCRs acima de 40 ms
      2.3 PCR_discontinuity  salto de PCR acima de 100 ms sem indicador de descontinuidade
      2.5 PTS_error          intervalo entre PTS de um PID acima de 700 ms

O tempo é medido pelo PCR do programa (TS de arquivo não tem horário de chegada).
Não substitui um analisador certificado; serve para testes automatizados do Morfeu.
"""
from __future__ import annotations

import json
import sys
from collections import defaultdict

PKT = 188
PCR_HZ = 27_000_000


def crc32_mpeg(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for b in data:
        crc ^= b << 24
        for _ in range(8):
            crc = ((crc << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if crc & 0x80000000 else (crc << 1) & 0xFFFFFFFF
    return crc


def analyze(path: str, pid_timeout_s: float = 5.0) -> dict:
    with open(path, "rb") as f:
        data = f.read()

    errors: dict[str, int] = defaultdict(int)
    examples: dict[str, str] = {}

    def err(code: str, msg: str) -> None:
        errors[code] += 1
        examples.setdefault(code, msg)

    last_cc: dict[int, int] = {}
    pmt_pids: set[int] = set()
    pcr_pid: int | None = None
    es_pids: set[int] = set()
    psi_buf: dict[int, bytearray] = {}
    now = None  # segundos, pelo PCR
    last_pcr = None
    last_seen: dict[int, float] = {}
    last_pat = last_pmt = None
    last_pts: dict[int, float] = {}
    packets = 0
    first_time = None

    def handle_section(pid: int, sec: bytes) -> None:
        nonlocal pmt_pids, pcr_pid, es_pids, last_pat, last_pmt
        if len(sec) < 3:
            return
        length = ((sec[1] & 0x0F) << 8) | sec[2]
        sec = sec[: 3 + length]
        if len(sec) < 3 + length:
            return
        if crc32_mpeg(sec) != 0:
            err("2.2_CRC_error", f"PID {pid:#x}")
            return
        table_id = sec[0]
        if pid == 0:
            if table_id != 0x00:
                err("1.3_PAT_error", f"table_id {table_id:#x} no PID 0")
                return
            if now is not None and last_pat is not None and now - last_pat > 0.5:
                err("1.3_PAT_error", f"intervalo de {now - last_pat:.3f} s")
            last_pat = now if now is not None else last_pat
            body = sec[8:-4]
            for i in range(0, len(body) - 3, 4):
                prog = (body[i] << 8) | body[i + 1]
                p = ((body[i + 2] & 0x1F) << 8) | body[i + 3]
                if prog != 0:
                    pmt_pids.add(p)
        elif pid in pmt_pids and table_id == 0x02:
            if now is not None and last_pmt is not None and now - last_pmt > 0.5:
                err("1.5_PMT_error", f"intervalo de {now - last_pmt:.3f} s")
            last_pmt = now if now is not None else last_pmt
            pcr_pid = ((sec[8] & 0x1F) << 8) | sec[9]
            pil = ((sec[10] & 0x0F) << 8) | sec[11]
            i = 12 + pil
            while i < len(sec) - 4:
                es_pid = ((sec[i + 1] & 0x1F) << 8) | sec[i + 2]
                es_pids.add(es_pid)
                i += 5 + (((sec[i + 3] & 0x0F) << 8) | sec[i + 4])

    for off in range(0, len(data) - PKT + 1, PKT):
        p = data[off : off + PKT]
        packets += 1
        if p[0] != 0x47:
            err("1.1_TS_sync_loss", f"offset {off}")
            continue
        tei = p[1] & 0x80
        pusi = p[1] & 0x40
        pid = ((p[1] & 0x1F) << 8) | p[2]
        scrambling = (p[3] >> 6) & 0x3
        afc = (p[3] >> 4) & 0x3
        cc = p[3] & 0x0F
        if tei:
            err("2.1_Transport_error", f"PID {pid:#x}")
        if pid == 0x1FFF:
            continue
        payload_start = 4
        discontinuity = False
        if afc & 0x2:
            af_len = p[4]
            payload_start = 5 + af_len
            if af_len > 0:
                flags = p[5]
                discontinuity = bool(flags & 0x80)
                if flags & 0x10 and af_len >= 7 and pid == pcr_pid:
                    base = (p[6] << 25) | (p[7] << 17) | (p[8] << 9) | (p[9] << 1) | (p[10] >> 7)
                    ext = ((p[10] & 1) << 8) | p[11]
                    t = (base * 300 + ext) / PCR_HZ
                    if last_pcr is not None:
                        gap = t - last_pcr
                        if gap > 0.1 and not discontinuity:
                            err("2.3_PCR_discontinuity", f"salto de {gap * 1000:.1f} ms")
                        elif gap > 0.040:
                            err("2.3_PCR_repetition", f"intervalo de {gap * 1000:.1f} ms")
                    last_pcr = t
                    now = t
                    if first_time is None:
                        first_time = t
        # Continuidade (pacotes só com adaptation field não incrementam o CC)
        if afc & 0x1:
            if pid in last_cc and not discontinuity:
                expected = (last_cc[pid] + 1) & 0x0F
                if cc != expected and cc != last_cc[pid]:
                    err("1.4_Continuity_count_error", f"PID {pid:#x}: esperado {expected}, veio {cc}")
            last_cc[pid] = cc
        if now is not None:
            last_seen[pid] = now
        if not afc & 0x1 or payload_start >= PKT:
            continue
        payload = p[payload_start:]
        # PSI
        if pid == 0 or pid in pmt_pids:
            if pid == 0 and scrambling:
                err("1.3_PAT_error", "PAT scrambled")
            if pusi:
                ptr = payload[0]
                if pid in psi_buf and ptr:
                    psi_buf[pid] += payload[1 : 1 + ptr]
                    handle_section(pid, bytes(psi_buf[pid]))
                psi_buf[pid] = bytearray(payload[1 + ptr :])
            elif pid in psi_buf:
                psi_buf[pid] += payload
            buf = psi_buf.get(pid)
            if buf and len(buf) >= 3:
                need = 3 + (((buf[1] & 0x0F) << 8) | buf[2])
                if len(buf) >= need:
                    handle_section(pid, bytes(buf[:need]))
                    del psi_buf[pid]
        # PTS
        elif pusi and not scrambling and pid in es_pids and len(payload) >= 14 and payload[:3] == b"\x00\x00\x01":
            if payload[7] & 0x80:
                b = payload[9:14]
                pts = (((b[0] >> 1) & 0x07) << 30 | b[1] << 22 | (b[2] >> 1) << 15 | b[3] << 7 | b[4] >> 1) / 90_000
                if pid in last_pts and 0 < pts - last_pts[pid] > 0.7:
                    err("2.5_PTS_error", f"PID {pid:#x}: intervalo de {pts - last_pts[pid]:.3f} s")
                last_pts[pid] = pts

    if now is not None:
        for pid in sorted(es_pids):
            if pid not in last_seen:
                err("1.6_PID_error", f"PID {pid:#x} referenciado e nunca visto")
            elif now - last_seen[pid] > pid_timeout_s:
                err("1.6_PID_error", f"PID {pid:#x} sem pacotes há {now - last_seen[pid]:.1f} s")
    if not pmt_pids:
        err("1.3_PAT_error", "nenhuma PAT encontrada")

    p1 = {k: v for k, v in errors.items() if k.startswith("1.")}
    p2 = {k: v for k, v in errors.items() if k.startswith("2.")}
    return {
        "file": path,
        "packets": packets,
        "duration_s": round((now - first_time), 3) if now is not None and first_time is not None else None,
        "es_pids": sorted(es_pids),
        "pcr_pid": pcr_pid,
        "priority1": p1,
        "priority2": p2,
        "examples": examples,
        "ok": not p1 and not p2,
    }


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    result = analyze(sys.argv[1])
    if "--json" in sys.argv:
        print(json.dumps(result, ensure_ascii=False, indent=2))
    else:
        status = "OK" if result["ok"] else "ERROS"
        print(f"{status}: {result['packets']} pacotes, {result['duration_s']} s, PIDs {result['es_pids']}")
        for k, v in {**result["priority1"], **result["priority2"]}.items():
            print(f"  {k}: {v} (ex.: {result['examples'][k]})")
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
