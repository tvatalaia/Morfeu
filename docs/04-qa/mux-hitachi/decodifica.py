#!/usr/bin/env python3
"""Decodifica o backup do TableGenerator da Hitachi (remux ISDB-T) e calcula o que ele implica."""
import json
import sys
import xml.etree.ElementTree as ET

root = ET.parse(sys.argv[1]).getroot()
g = lambda e, t: (e.findtext(t) or "").strip()

bp = root.find("Broadcaster__Parameters")
net_id = int(g(bp, "Network__ID"))
out = {"rede": {k: g(bp, k) for k in ("Network__Name", "TS__Name", "Network__ID", "Area__Code",
                                         "Virtual__Channel", "RF__Channel")}}

TIPOS = {0: "TV (full-seg)", 1: "dados", 2: "?", 3: "recepção parcial (1SEG)"}
STREAM_TYPE = {27: "H.264 vídeo", 17: "AAC (LATM) áudio", 6: "PES privado (legenda ARIB/ABNT)",
               11: "DSM-CC (carrossel de dados Ginga)", 5: "seções privadas (AIT Ginga)", 2: "MPEG-2 vídeo",
               15: "AAC (ADTS) áudio"}
servs = []
for s in root.find("list"):
    sid = int(g(s, "Service__Number"))
    streams = [{"pid": int(g(x, "PID")), "tipo": int(g(x, "Stream__Type")),
                "tipo_nome": STREAM_TYPE.get(int(g(x, "Stream__Type")), "?"),
                "component_tag": int(g(x, "Component__Tag")), "nome": g(x, "Stream__Name"),
                "descritores": g(x, "Descriptors__Info")} for x in s.find("Streams")]
    servs.append({
        "nome": g(s, "Service__Name"), "camada": g(s, "Hierarchical__Layer"), "service_id": sid,
        "service_id_hex": f"0x{sid:04X}",
        # ABNT NBR 15603-2: bits 15..5 = network_id (11 bits), 4..3 = tipo, 2..0 = número
        "sid_rede": sid >> 5, "sid_tipo": (sid >> 3) & 3, "sid_tipo_nome": TIPOS[(sid >> 3) & 3],
        "sid_numero": sid & 7, "sid_bate_com_network_id": (sid >> 5) == (net_id & 0x7FF),
        "pmt": int(g(s, "PMT")), "pmt_hex": f"0x{int(g(s, 'PMT')):04X}", "pcr": int(g(s, "PCR")),
        "pcr_em_pid_proprio": int(g(s, "PCR")) not in [x["pid"] for x in streams],
        "versao_pmt": int(g(s, "Version")), "service_type": g(s, "Service__Type"),
        "recepcao_parcial": g(s, "Partial__Reception"),
        "eit": {k: g(s, k) for k in ("EIT__Schedule", "EIT__PF", "EIT-H", "EIT-M", "EIT-L")},
        "streams": streams})
out["servicos"] = servs

# capacidade ISDB-T (6 MHz): modo 3 = 384 portadoras de dados por segmento, símbolo útil 1008 µs
MODO = {"mode_1": (96, 252e-6), "mode_2": (192, 504e-6), "mode_3": (384, 1008e-6)}
GI = {"guardInterval_1_4": 1 / 4, "guardInterval_1_8": 1 / 8, "guardInterval_1_16": 1 / 16,
      "guardInterval_1_32": 1 / 32}
BITS = {"DQPSK": 2, "QPSK": 2, "QAM16": 4, "QAM64": 6}
FEC = {"FEC_1_2": 1 / 2, "FEC_2_3": 2 / 3, "FEC_3_4": 3 / 4, "FEC_5_6": 5 / 6, "FEC_7_8": 7 / 8}
tm = root.find("TMCC__Parameters")
carriers, tu = MODO[g(tm, "Mode")]
gi = GI[g(tm, "Guard__Interval")]
ts_sym = tu * (1 + gi)
camadas = []
for nome, layer in zip("ABC", tm.find("Layers")):
    segs = g(layer, "Number__Segments")
    if segs == "Segments_OFF":
        continue
    n = int(segs.split("_")[1])
    por_seg = carriers * BITS[g(layer, "Modulation")] * FEC[g(layer, "FEC")] * 188 / 204 / ts_sym
    camadas.append({"camada": nome, "segmentos": n, "modulacao": g(layer, "Modulation"),
                    "fec": g(layer, "FEC"), "intercalamento": g(layer, "Timer__Interleaving"),
                    "kbps_por_segmento": round(por_seg / 1e3, 2), "kbps_camada": round(n * por_seg / 1e3, 1)})
out["tmcc"] = {"modo": g(tm, "Mode"), "intervalo_de_guarda": g(tm, "Guard__Interval"),
               "recepcao_parcial": g(tm, "Partial__Reception"), "camadas": camadas,
               "total_util_kbps": round(sum(c["kbps_camada"] for c in camadas), 1),
               "bloco_LayerA_legado": {k: g(tm.find("LayerA"), k) for k in ("FEC", "Modulation", "Number__Segments")}}
vt = root.find("VersionTables")
out["versoes"] = {c.tag: c.text for c in vt}
json.dump(out, sys.stdout, ensure_ascii=False, indent=1)
