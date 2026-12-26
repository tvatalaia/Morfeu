/** Formulário do re-mux de BTS (ADR-009): rascunho, frequência do canal e corpo da API. */
import type { components } from "../api/schema";

type Remux = components["schemas"]["Remux"];
type NitPatch = components["schemas"]["NitPatch"];
export type Layout = components["schemas"]["RemuxLayout"];
export type Layer = components["schemas"]["RemuxLayer"];
export type Modulation = Layer["modulation"];
export type CodeRate = Layer["code_rate"];
export type Guard = Layout["guard"];

export const MODULATIONS: Modulation[] = ["DQPSK", "QPSK", "16QAM", "64QAM"];
export const CODE_RATES: CodeRate[] = ["1/2", "2/3", "3/4", "5/6", "7/8"];
export const GUARDS: Guard[] = ["1/4", "1/8", "1/16", "1/32"];
export const LAYER_NAMES = ["A", "B", "C"] as const;

/** Taxa do BTS (512/63 × 4 Mbit/s). */
const RATE_BPS = (512 / 63) * 4e6;
/** Posições do BTS por quadro no modo 1 (dobra a cada modo). */
const SLOTS_MODE1: Record<Guard, number> = { "1/4": 1280, "1/8": 1152, "1/16": 1088, "1/32": 1056 };
/** Pacotes por segmento por quadro no modo 1 (ABNT NBR 15601; dobra a cada modo). */
const TSP_MODE1: Record<Modulation, number[]> = {
  DQPSK: [12, 16, 18, 20, 21],
  QPSK: [12, 16, 18, 20, 21],
  "16QAM": [24, 32, 36, 40, 42],
  "64QAM": [36, 48, 54, 60, 63],
};

/** Entrelaçamento temporal permitido em cada modo. */
export function interleavings(mode: number): number[] {
  return mode === 1 ? [0, 4, 8, 16] : mode === 2 ? [0, 2, 4, 8] : [0, 1, 2, 4];
}

/** Capacidade da camada em Mbit/s, como o servidor calcula (o modo se cancela). */
export function layerMbps(guard: Guard, l: Layer): number {
  const tsp = l.segments * TSP_MODE1[l.modulation][CODE_RATES.indexOf(l.code_rate)];
  return (tsp * 188 * 8 * RATE_BPS) / (SLOTS_MODE1[guard] * 204 * 8) / 1e6;
}

export const segmentsTotal = (l: Layout) => l.layers.reduce((a, x) => a + x.segments, 0);

/** A transmissão da Hitachi hoje: modo 3, guarda 1/16, 1SEG em A e B com 12 segmentos. */
export function hitachiLayout(): Layout {
  return {
    mode: 3,
    guard: "1/16",
    partial: true,
    layers: [
      { segments: 1, modulation: "QPSK", code_rate: "2/3", interleaving: 2, source: "A" },
      { segments: 12, modulation: "16QAM", code_rate: "3/4", interleaving: 2, source: "B" },
    ],
  };
}

/** Copia a transmissão que chega (TMCC do IIP), cada camada levando o conteúdo dela mesma. */
export function layoutFromTmcc(t: Layout): Layout {
  return {
    ...t,
    layers: t.layers.map((l, i) => ({ ...l, source: LAYER_NAMES[i] })),
  };
}

/** Ao trocar o modo, o entrelaçamento vai para o valor de mesma posição no modo novo. */
export function withMode(l: Layout, mode: Layout["mode"]): Layout {
  const from = interleavings(l.mode);
  const to = interleavings(mode);
  return {
    ...l,
    mode,
    layers: l.layers.map((x) => ({
      ...x,
      interleaving: to[Math.max(0, from.indexOf(x.interleaving))],
    })),
  };
}

type Udp = { address: string; port: number; interface?: string };

type SrtOut = components["schemas"]["RemuxSrt"];

/** Corpo de criação e edição do re-mux. */
export interface RemuxBody {
  name: string;
  input: Udp;
  output?: Udp;
  output_rtp: boolean;
  patch: NitPatch;
  layout?: Layout | null;
  output_srt?: SrtOut | null;
  edge_status_url?: string | null;
}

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
  /** Muda modulação e camadas (H2): o BTS é remontado. */
  rebuild: boolean;
  layout: Layout;
  /** Saída: UDP/RTP ou SRT até o Morfeu Edge (H3). */
  transport: "udp" | "srt";
  srtMode: "caller" | "listener";
  srtAddress: string;
  srtPort: string;
  srtLatency: string;
  /** Senha nova; vazio = mantém a salva (ou sem senha). */
  srtPass: string;
  edgeUrl: string;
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
    rebuild: r?.layout != null,
    layout: r?.layout ?? hitachiLayout(),
    transport: r?.output_srt ? "srt" : "udp",
    srtMode: r?.output_srt?.mode ?? "caller",
    srtAddress: r?.output_srt?.address ?? "",
    srtPort: s(r?.output_srt?.port ?? 9000),
    srtLatency: s(r?.output_srt?.latency_ms ?? 1000),
    srtPass: "",
    edgeUrl: r?.edge_status_url ?? "",
  };
}

/** Senha salva do SRT (os 4 últimos caracteres), se houver. */
export function savedPass(r?: Remux): string | null {
  const p = r?.output_srt?.passphrase as { set?: boolean; last4?: string } | undefined;
  return p?.set ? (p.last4 ?? "") : null;
}

export const num = (v: string) => (v.trim() === "" ? undefined : Number(v));

/**
 * Corpo para a API: campos vazios do novo canal ficam como vêm do mux. Sem "mudar modulação e
 * camadas", não manda `layout` (ou manda `null` se o re-mux tinha, para voltar a só trocar a NIT).
 */
export function bodyFrom(d: Draft, prev?: Remux): RemuxBody {
  const hadLayout = prev?.layout != null;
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
  const srt = d.transport === "srt";
  const pass = d.srtPass
    ? { value: d.srtPass }
    : savedPass(prev) !== null
      ? { set: true }
      : undefined;
  const edge = d.edgeUrl.trim();
  return {
    name: d.name.trim(),
    input: udp(d.inAddress, d.inPort, d.inIface),
    ...(srt ? {} : { output: udp(d.outAddress, d.outPort, d.outIface) }),
    output_rtp: d.rtp,
    patch: p,
    ...(d.rebuild ? { layout: d.layout } : hadLayout ? { layout: null } : {}),
    ...(srt
      ? {
          output_srt: {
            mode: d.srtMode,
            address: d.srtAddress.trim(),
            port: Number(d.srtPort),
            latency_ms: Number(d.srtLatency),
            ...(pass ? { passphrase: pass } : {}),
          } as SrtOut,
        }
      : prev?.output_srt
        ? { output_srt: null }
        : {}),
    ...(edge ? { edge_status_url: edge } : prev?.edge_status_url ? { edge_status_url: null } : {}),
  };
}

export const fmt = (v: number) => v.toLocaleString("pt-BR", { maximumFractionDigits: 2 });

export function describeLayer(l: Layer) {
  return `${l.segments} seg · ${l.modulation} ${l.code_rate} · TI ${l.interleaving}`;
}
