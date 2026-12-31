/** Modelo de canal novo e leitura/escrita por caminho (`outputs[1].srt.port`). */

export type Json = Record<string, unknown>;

export const DEFAULT_CHANNEL: Json = {
  name: "",
  type: "encoder",
  protected: false,
  autostart: true,
  input: { kind: "sdi", sdi_port_id: "decklink:0:0" },
  config: {
    video: {
      codec: "h264",
      profile: "high",
      width: 1920,
      height: 1080,
      scan: "interlaced",
      fps: "30000/1001",
      bitrate_kbps: 12000,
      gop_frames: 30,
      cpu_usage: "normal",
    },
    audio: [{ pairs: [1], codec: "aac_lc", bitrate_kbps: 192, lang: "por", pid: 258 }],
    ts: { service_id: 1, pmt_pid: 256, pcr_pid: 257, video_pid: 257, mux_rate_kbps: 15000 },
    scte: { manual: false, from_scte104: false, auto_return: true },
    captions: { passthrough_608_708: true, webvtt: false, absence_alarm_s: 30, auto: "off" },
  },
  outputs: [],
};

/** Lê `a.b[0].c`. */
export function getPath(obj: unknown, path: string): unknown {
  return path
    .replace(/\[(\d+)\]/g, ".$1")
    .split(".")
    .reduce<unknown>((o, k) => (o && typeof o === "object" ? (o as Json)[k] : undefined), obj);
}

/** Devolve uma cópia com `path` = `value` (cria o que faltar; `undefined` remove). */
export function setPath<T>(obj: T, path: string, value: unknown): T {
  const keys = path.replace(/\[(\d+)\]/g, ".$1").split(".");
  const root: Json = structuredClone(obj) as Json;
  let cur: Json = root;
  keys.slice(0, -1).forEach((k, i) => {
    const next = cur[k];
    if (next === undefined || next === null || typeof next !== "object") {
      cur[k] = /^\d+$/.test(keys[i + 1]) ? [] : {};
    }
    cur = cur[k] as Json;
  });
  const last = keys[keys.length - 1];
  if (value === undefined) delete cur[last];
  else cur[last] = value;
  return root as T;
}

/** Campos que a API devolve na leitura das saídas e não fazem parte da configuração. */
const READ_ONLY = ["url", "status"];

function clean(o: Json): Json {
  const c: Json = { ...o };
  for (const k of READ_ONLY) delete c[k];
  return c;
}

export interface OutputPlan {
  remove: string[];
  update: { id: string; body: Json }[];
  add: Json[];
}

/**
 * Diferença entre as saídas gravadas e as do editor, para aplicar uma a uma, a quente,
 * com o canal no ar (US-2.3: mexer numa saída não derruba as outras). Uma alteração vai
 * como JSON Merge Patch: o que sumiu do editor vai como `null`.
 */
export function planOutputs(saved: Json[], draft: Json[]): OutputPlan {
  const byId = new Map(saved.map((o) => [String(o.id), clean(o)]));
  const kept = new Set<string>();
  const plan: OutputPlan = { remove: [], update: [], add: [] };
  for (const raw of draft) {
    const o = clean(raw);
    const id = o.id === undefined ? undefined : String(o.id);
    const before = id === undefined ? undefined : byId.get(id);
    if (!before || id === undefined) {
      const { id: _drop, ...body } = o;
      void _drop;
      plan.add.push(body);
      continue;
    }
    kept.add(id);
    if (JSON.stringify(before) === JSON.stringify(o)) continue;
    const body: Json = { ...o };
    delete body.id;
    for (const k of Object.keys(before)) if (!(k in o)) body[k] = null;
    plan.update.push({ id, body });
  }
  for (const id of byId.keys()) if (!kept.has(id)) plan.remove.push(id);
  return plan;
}
