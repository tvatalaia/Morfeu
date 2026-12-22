#!/usr/bin/env python3
"""Confere um TS contra a tabela do mux Hitachi (ADR-007).

Para cada serviço do backup que estiver no TS:
- PMT: PID da PMT, PCR_PID, PIDs, stream_type e component tag de vídeo e áudio iguais à tabela;
- PCR: o PID de PCR da tabela tem PCR, no máximo a cada 40 ms;
- áudio: todo PES dos PIDs de áudio é LOAS/LATM válido (sincronismo e tamanhos batem);
- legenda (stream_type 6): na PMT como na tabela e todo PES no formato ABNT (0xBD, data_identifier
  0x80, CRC-16 de cada grupo de dados); sem legenda no TS é só aviso (canal sem CC na entrada).
Ginga não entra (não é gerado pelo Morfeu).
Uso: confere_isdb.py <backup.xml> <arquivo.ts>   (sai com 1 se houver diferença)
"""
import sys
import xml.etree.ElementTree as ET
from collections import defaultdict

tab = ET.parse(sys.argv[1]).getroot()
g = lambda e, t: (e.findtext(t) or "").strip()
data = open(sys.argv[2], "rb").read()
pk = [data[i:i + 188] for i in range(0, len(data) - 187, 188) if data[i] == 0x47]
pid = lambda p: ((p[1] & 0x1F) << 8) | p[2]

def payload(p):
    afc = (p[3] >> 4) & 3
    if afc == 1:
        return p[4:]
    if afc == 3:
        return p[5 + p[4]:]
    return b""

def pcr(p):
    if not ((p[3] >> 4) & 2) or p[4] < 7 or not (p[5] & 0x10):
        return None
    b = p[6:12]
    return ((b[0] << 25 | b[1] << 17 | b[2] << 9 | b[3] << 1 | b[4] >> 7) * 300) + ((b[4] & 1) << 8 | b[5])

# PAT e PMTs
sections = {}
for p in pk:
    if p[1] & 0x40:
        pl = payload(p)
        if not pl:
            continue
        s = pl[1 + pl[0]:]
        if len(s) > 3:
            sections.setdefault(pid(p), s[:3 + ((s[1] & 0x0F) << 8 | s[2])])
pat = sections.get(0)
programs = {}
for i in range(8, 3 + ((pat[1] & 0x0F) << 8 | pat[2]) - 4, 4):
    programs[pat[i] << 8 | pat[i + 1]] = (pat[i + 2] & 0x1F) << 8 | pat[i + 3]

def parse_pmt(s):
    pcr_pid = (s[8] & 0x1F) << 8 | s[9]
    info = (s[10] & 0x0F) << 8 | s[11]
    end = 3 + ((s[1] & 0x0F) << 8 | s[2]) - 4
    i, es = 12 + info, {}
    while i + 5 <= end:
        st, epid, ln = s[i], (s[i + 1] & 0x1F) << 8 | s[i + 2], (s[i + 3] & 0x0F) << 8 | s[i + 4]
        d, tags, j, other = s[i + 5:i + 5 + ln], [], 0, []
        while j + 2 <= len(d):
            (tags if d[j] == 0x52 else other).append(d[j + 2] if d[j] == 0x52 else d[j])
            j += 2 + d[j + 1]
        es[epid] = (st, tags, other)
        i += 5 + ln
    return pcr_pid, es

def crc16(b):
    c = 0
    for x in b:
        c ^= x << 8
        for _ in range(8):
            c = ((c << 1) ^ 0x1021) & 0xFFFF if c & 0x8000 else (c << 1) & 0xFFFF
    return c

def pes_of(want):
    out, cur = [], None
    for p in pk:
        if pid(p) != want:
            continue
        if p[1] & 0x40:
            if cur is not None:
                out.append(cur)
            cur = bytearray(payload(p))
        elif cur is not None:
            cur += payload(p)
    return out

erros, ok, avisos = [], [], []
for s in tab.find("list"):
    sid, name = int(g(s, "Service__Number")), g(s, "Service__Name")
    if sid not in programs:
        continue
    want_pmt, want_pcr = int(g(s, "PMT")), int(g(s, "PCR"))
    if programs[sid] != want_pmt:
        erros.append(f"{name}: PMT no PID {programs[sid]}, tabela diz {want_pmt}")
        continue
    pcr_pid, es = parse_pmt(sections[want_pmt])
    if pcr_pid != want_pcr:
        erros.append(f"{name}: PCR_PID {pcr_pid}, tabela diz {want_pcr}")
    for x in s.find("Streams"):
        epid, st, tag = int(g(x, "PID")), int(g(x, "Stream__Type")), int(g(x, "Component__Tag"))
        if st not in (27, 17, 6):
            continue  # Ginga: fora do Morfeu
        if st == 6 and epid not in es:
            avisos.append(f"{name}: sem legenda no PID {epid} (o canal precisa de CC na entrada)")
            continue
        if epid not in es:
            erros.append(f"{name}: falta o PID {epid} ({g(x, 'Stream__Name')})")
            continue
        got_st, tags, other = es[epid]
        if got_st != st:
            erros.append(f"{name}: PID {epid} com stream_type 0x{got_st:02X}, tabela diz 0x{st:02X}")
        if tags != [tag]:
            erros.append(f"{name}: PID {epid} com component tag {tags}, tabela diz [{tag}]")
        if other:
            erros.append(f"{name}: PID {epid} com descritores a mais {['0x%02X' % t for t in other]}")
    # PCR
    times = [(i, pcr(p)) for i, p in enumerate(pk) if pid(p) == want_pcr and pcr(p) is not None]
    if len(times) < 2:
        erros.append(f"{name}: sem PCR no PID {want_pcr}")
    else:
        gaps = [(b[1] - a[1]) / 27000 for a, b in zip(times, times[1:]) if b[1] > a[1]]
        if max(gaps) > 40:
            erros.append(f"{name}: PCR com intervalo de {max(gaps):.1f} ms (máximo 40)")
        ok.append(f"{name}: PCR no PID {want_pcr}, {len(times)} amostras, intervalo máx. {max(gaps):.1f} ms")
    # áudio LATM
    for x in s.find("Streams"):
        if int(g(x, "Stream__Type")) != 17:
            continue
        apid, pes, cur = int(g(x, "PID")), [], None
        for p in pk:
            if pid(p) != apid:
                continue
            if p[1] & 0x40:
                if cur is not None:
                    pes.append(cur)
                cur = bytearray(payload(p))
            elif cur is not None:
                cur += payload(p)
        frames = bad = 0
        for b in pes:
            k = 9 + b[8]
            while k < len(b):
                if len(b) - k < 3 or b[k] != 0x56 or (b[k + 1] & 0xE0) != 0xE0:
                    bad += 1
                    break
                k += 3 + ((b[k + 1] & 0x1F) << 8 | b[k + 2])
                frames += 1
            if k > len(b):
                bad += 1
        if bad or not frames:
            erros.append(f"{name}: PID {apid} com {bad} PES fora do LATM ({frames} quadros bons)")
        else:
            ok.append(f"{name}: PID {apid} com {len(pes)} PES e {frames} quadros LATM válidos")

    # legenda ABNT
    for x in s.find("Streams"):
        cpid = int(g(x, "PID"))
        if int(g(x, "Stream__Type")) != 6 or cpid not in es:
            continue
        pes = pes_of(cpid)
        bad, groups, texts = 0, [0, 0], []
        for b in pes:
            plen = (b[4] << 8 | b[5]) + 6
            k = 9 + b[8]
            grp = bytes(b[k + 3:plen]) if len(b) >= plen else b""
            if b[:4] != b"\x00\x00\x01\xbd" or not (b[7] & 0x80) or b[k:k + 3] != b"\x80\xff\xf0" \
                    or len(grp) < 7 or len(grp) != 5 + (grp[3] << 8 | grp[4]) + 2 or crc16(grp):
                bad += 1
                continue
            gid = grp[0] >> 2 & 0x1F
            groups[min(gid, 1)] += 1
            if gid and gid != 0x20:
                body, txt, n = grp[5 + 4 + 5:-2], [], 0
                while n < len(body):
                    c = body[n]
                    if c == 0x1C:  # APS: linha e coluna
                        txt.append(" / " if txt else "")
                        n += 3
                        continue
                    if 0x20 <= c < 0x7F or c >= 0xA1:
                        txt.append(bytes([c]).decode("latin-1"))
                    n += 1
                t_ = " ".join("".join(txt).split()).strip(" /")
                if t_ and t_ not in texts:
                    texts.append(t_)
        if bad or not groups[0] or not groups[1]:
            erros.append(f"{name}: legenda no PID {cpid} com {bad} PES fora do formato ABNT "
                         f"({groups[0]} de gestão, {groups[1]} de texto)")
        else:
            ok.append(f"{name}: legenda no PID {cpid} com {groups[0]} PES de gestão e {groups[1]} de texto; "
                      f"exemplos: {texts[:3]}")

print("\n".join("OK  " + o for o in ok))
print("\n".join("AVISO " + a for a in avisos))
print("\n".join("ERRO " + e for e in erros) or "Nenhuma diferença com a tabela da Hitachi (vídeo, áudio, PCR e legenda).")
sys.exit(1 if erros else 0)
