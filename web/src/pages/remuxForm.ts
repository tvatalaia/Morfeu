/** Formulário do re-mux de BTS (ADR-009): rascunho, frequência do canal e corpo da API. */
import type { components } from "../api/schema";

type Remux = components["schemas"]["Remux"];
type NitPatch = components["schemas"]["NitPatch"];

/** Frequência central do canal físico (MHz), como o servidor calcula; `null` fora da faixa. */
export function channelMHz(ch: number): number | null {
  if (ch >= 7 && ch <= 13) return 177 + 6 * (ch - 7) + 1 / 7;
  if (ch >= 14 && ch <= 51) return 473 + 6 * (ch - 14) + 1 / 7;
  return null;
}

export interface Draft {
  name: string;
  inAddress: string;
  inPort: string;
  inIface: string;
  outAddress: string;
  outPort: string;
  outIface: string;
  rtp: boolean;
  channel: string;
  area: string;
  rcKey: string;
  tsName: string;
  netName: string;
}

export const s = (v?: number | string | null) => (v == null ? "" : String(v));

export function draftFrom(r?: Remux): Draft {
  return {
    name: r?.name ?? "",
    inAddress: r?.input.address ?? "239.10.0.1",
    inPort: s(r?.input.port ?? 5000),
    inIface: r?.input.interface ?? "",
    outAddress: r?.output.address ?? "",
    outPort: s(r?.output.port ?? 5000),
    outIface: r?.output.interface ?? "",
    rtp: r?.output_rtp ?? false,
    channel: s(r?.patch.channel),
    area: s(r?.patch.area_code),
    rcKey: s(r?.patch.remote_control_key),
    tsName: r?.patch.ts_name ?? "",
    netName: r?.patch.network_name ?? "",
  };
}

export const num = (v: string) => (v.trim() === "" ? undefined : Number(v));

/** Corpo para a API: campos vazios do novo canal ficam como vêm do mux. */
export function bodyFrom(d: Draft) {
  const p: NitPatch = {};
  if (num(d.channel) !== undefined) p.channel = num(d.channel);
  if (num(d.area) !== undefined) p.area_code = num(d.area);
  if (num(d.rcKey) !== undefined) p.remote_control_key = num(d.rcKey);
  if (d.tsName.trim()) p.ts_name = d.tsName.trim();
  if (d.netName.trim()) p.network_name = d.netName.trim();
  const udp = (address: string, port: string, iface: string) => ({
    address: address.trim(),
    port: Number(port),
    ...(iface.trim() ? { interface: iface.trim() } : {}),
  });
  return {
    name: d.name.trim(),
    input: udp(d.inAddress, d.inPort, d.inIface),
    output: udp(d.outAddress, d.outPort, d.outIface),
    output_rtp: d.rtp,
    patch: p,
  };
}
