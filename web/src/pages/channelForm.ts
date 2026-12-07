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
    },
    audio: [{ pairs: [1], codec: "aac_lc", bitrate_kbps: 192, lang: "por", pid: 258 }],
    ts: { service_id: 1, pmt_pid: 256, pcr_pid: 257, video_pid: 257, mux_rate_kbps: 15000 },
    scte: { manual: false, from_scte104: false, auto_return: true },
    captions: { passthrough_608_708: true, webvtt: false, absence_alarm_s: 30 },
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
