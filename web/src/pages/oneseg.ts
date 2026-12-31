/** Programa 1seg (PIP) no formulário do canal: valores iniciais e exibição de PIDs. */
import { getPath, type Json } from "./channelForm";

/** PID em decimal com o hexadecimal entre parênteses, ex.: 641 (0x0281). */
export function pidText(pid: unknown): string {
  const n = Number(pid);
  if (!Number.isInteger(n) || n < 0) return "";
  return `${n} (0x${n.toString(16).toUpperCase().padStart(4, "0")})`;
}

/**
 * 1seg como na tabela da Hitachi e no Kyrion: serviço do principal com o tipo 1seg
 * (+0x18, ex.: 8224 → 8248), PMT 8136 (0x1FC8), vídeo 641, PCR 512, áudio 643 e legenda
 * 530 quando o principal tem legenda ABNT.
 */
export function defaultOneseg(c: Json): Json {
  const sid = Number(getPath(c, "config.ts.service_id") ?? 1);
  const name = String(getPath(c, "config.ts.service_name") ?? "").trim();
  const hasCaption = getPath(c, "config.ts.caption_pid") != null;
  const oneSid = ((sid & ~0x1f) | 0x18) & 0xffff;
  return {
    width: 320,
    height: 180,
    video_bitrate_kbps: 289,
    gop_frames: 30,
    audio_track: 0,
    audio_codec: "he_aac_v2",
    audio_bitrate_kbps: 32,
    service_id: oneSid === sid ? sid + 1 : oneSid,
    service_name: name ? `${name} 1SEG` : "1SEG",
    pmt_pid: 8136,
    video_pid: 641,
    pcr_pid: 512,
    audio_pid: 643,
    ...(hasCaption ? { caption_pid: 530 } : {}),
    mux_rate_kbps: 2000,
  };
}
