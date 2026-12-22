#!/usr/bin/env python3
"""Gera, em XML do TSDuck, as tabelas que o remux Hitachi transmite com este backup.

Saída: uma pasta com pat.xml, pmt_<sid>.xml, nit.xml, sdt.xml e tot.xml. O que o backup não
traz (TSID, identificação do sistema, tipo de transmissão por camada) vai com o valor usual
do ISDB-Tb e está marcado como SUPOSIÇÃO no relatório.
"""
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from xml.sax.saxutils import quoteattr as q

src, out = sys.argv[1], Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
root = ET.parse(src).getroot()
g = lambda e, t: (e.findtext(t) or "").strip()
bp = root.find("Broadcaster__Parameters")
vt = root.find("VersionTables")
net_id = int(g(bp, "Network__ID"))
tsid = net_id  # SUPOSIÇÃO: o backup não traz o TSID; no ISDB-Tb costuma ser igual ao network_id
ts_name = g(bp, "TS__Name")
rf = float(g(bp, "RF__Channel"))
freq_hz = round((470 + (rf - 14) * 6 + 3 + 1 / 7) * 1e6)  # UHF 6 MHz, centro + 1/7 MHz
SERVICE_TYPE = {"TV": 0x01, "Data": 0xC0}


def raw_descriptors(text):
    """'0x14 0x0D ...' -> [(tag, bytes)] no formato TLV."""
    b = bytes(int(x, 16) for x in text.split())
    i, res = 0, []
    while i + 2 <= len(b):
        tag, ln = b[i], b[i + 1]
        res.append((tag, b[i + 2:i + 2 + ln], len(b[i + 2:i + 2 + ln]) == ln))
        i += 2 + ln
    return res


def wrap(body):
    return f'<?xml version="1.0" encoding="UTF-8"?>\n<tsduck>\n{body}\n</tsduck>\n'


servs = list(root.find("list"))
# PAT
pat = [f'  <PAT version={q(g(vt, "Version__PAT"))} transport_stream_id="{tsid}" network_PID="0x0010">']
for s in servs:
    pat.append(f'    <service service_id="{g(s, "Service__Number")}" program_map_PID="{g(s, "PMT")}"/>')
pat.append("  </PAT>")
(out / "pat.xml").write_text(wrap("\n".join(pat)))

# PMTs
for s in servs:
    sid = g(s, "Service__Number")
    lines = [f'  <PMT version={q(g(s, "Version"))} service_id="{sid}" PCR_PID="{g(s, "PCR")}">']
    for x in s.find("Streams"):
        lines.append(f'    <component elementary_PID="{g(x, "PID")}" stream_type="{g(x, "Stream__Type")}">')
        lines.append(f'      <stream_identifier_descriptor component_tag="{g(x, "Component__Tag")}"/>')
        for tag, body, ok in raw_descriptors(g(x, "Descriptors__Info")):
            lines.append(f'      <generic_descriptor tag="0x{tag:02X}">{body.hex().upper()}</generic_descriptor>')
        lines.append("    </component>")
    lines.append("  </PMT>")
    (out / f"pmt_{sid}.xml").write_text(wrap("\n".join(lines)))

# NIT (atual)
by_layer = {g(s, "Hierarchical__Layer"): s for s in servs}
partial = [g(s, "Service__Number") for s in servs if g(s, "Partial__Reception") == "true"]
nit = [f'  <NIT version={q(g(vt, "Version__NIT"))} network_id="{net_id}">',
       f'    <network_name_descriptor network_name={q(g(bp, "Network__Name"))}/>',
       # SUPOSIÇÃO: radiodifusão (0) e identificador ISDB-T (3); o backup traz "ND"
       '    <system_management_descriptor broadcasting_flag="0" broadcasting_identifier="3" '
       'additional_broadcasting_identification="0"/>',
       f'    <transport_stream transport_stream_id="{tsid}" original_network_id="{net_id}">',
       "      <service_list_descriptor>"]
for s in servs:
    nit.append(f'        <service service_id="{g(s, "Service__Number")}" '
               f'service_type="0x{SERVICE_TYPE[g(s, "Service__Type")]:02X}"/>')
nit += ["      </service_list_descriptor>",
        f'      <ISDB_terrestrial_delivery_system_descriptor area_code="{g(bp, "Area__Code")}" '
        f'guard_interval="1/16" transmission_mode="mode3">',
        f'        <frequency value="{freq_hz}"/>',
        "      </ISDB_terrestrial_delivery_system_descriptor>",
        "      <partial_reception_descriptor>"]
nit += [f'        <service id="{p}"/>' for p in partial]
nit += ["      </partial_reception_descriptor>",
        f'      <TS_information_descriptor remote_control_key_id="{g(bp, "Virtual__Channel")}" ts_name={q(ts_name)}>']
# transmission_type_info: bits 7-6 = tipo (00 a, 01 b, 10 c), bits 5-4 = modulação
# (00 64QAM, 01 16QAM, 10 QPSK/DQPSK), bits 3-0 = 1111. Tirado das camadas do backup.
MOD = {"QAM64": 0, "QAM16": 1, "QPSK": 2, "DQPSK": 2}
layers = [l for l in root.find("TMCC__Parameters").find("Layers") if g(l, "Modulation") != "OFF"]
for i, (layer, tm_layer) in enumerate(zip("ABC", layers)):
    info = f"0x{(i << 6) | (MOD[g(tm_layer, 'Modulation')] << 4) | 0x0F:02X}"
    if layer in by_layer:
        nit += [f'        <transmission_type transmission_type_info="{info}">',
                f'          <service id="{g(by_layer[layer], "Service__Number")}"/>',
                "        </transmission_type>"]
nit += ["      </TS_information_descriptor>", "    </transport_stream>", "  </NIT>"]
(out / "nit.xml").write_text(wrap("\n".join(nit)))

# SDT (atual)
sdt = [f'  <SDT version={q(g(vt, "Version__SDT"))} transport_stream_id="{tsid}" original_network_id="{net_id}">']
for s in servs:
    eit_pf = "true" if g(s, "EIT__PF") == "true" else "false"
    eit_s = "true" if g(s, "EIT__Schedule") == "true" else "false"
    sdt += [f'    <service service_id="{g(s, "Service__Number")}" EIT_schedule={q(eit_s)} '
            f'EIT_present_following={q(eit_pf)} running_status="running" CA_mode="false">',
            f'      <service_descriptor service_type="0x{SERVICE_TYPE[g(s, "Service__Type")]:02X}" '
            f'service_provider_name={q(g(bp, "Network__Name"))} service_name={q(g(s, "Service__Name"))}/>',
            "    </service>"]
sdt.append("  </SDT>")
(out / "sdt.xml").write_text(wrap("\n".join(sdt)))

# TOT (relógio dos receptores), horário de Brasília
(out / "tot.xml").write_text(wrap(
    '  <TOT UTC_time="2026-12-21 22:00:00">\n'
    '    <local_time_offset_descriptor>\n'
    '      <region country_code="BRA" country_region_id="0" local_time_offset="-180" '
    'time_of_change="2027-12-31 00:00:00" next_time_offset="-180"/>\n'
    "    </local_time_offset_descriptor>\n  </TOT>"))

# descritores Ginga mal formados (tamanho declarado diferente do conteúdo)
for s in servs:
    for x in s.find("Streams"):
        for tag, body, ok in raw_descriptors(g(x, "Descriptors__Info")):
            if not ok:
                print(f"AVISO {g(s, 'Service__Name')} PID {g(x, 'PID')}: descritor 0x{tag:02X} truncado")
print("TSID", tsid, "frequência", freq_hz, "Hz")
