/** Tipos usados pelo painel (espelham o `openapi.yaml` e o `API_SPEC.md`). */

export type ChannelState =
  | "stopped"
  | "starting"
  | "on_air"
  | "no_input"
  | "degraded"
  | "restarting"
  | "stopping"
  | "failed";

export type ChannelType = "encoder" | "decoder" | "transcoder";
export type Severity = "critical" | "major" | "minor" | "warning" | "info";

export interface SrtStats {
  rtt_ms: number;
  bandwidth_kbps: number;
  loss_pct: number;
  retransmitted: number;
  dropped: number;
  /** Quedas da conexão na última hora. */
  drops_1h?: number;
}

export interface OutputMetrics {
  state: string;
  bitrate_kbps: number;
  srt?: SrtStats | null;
  peer?: string | null;
}

export interface Metrics {
  input_present: boolean;
  input_format?: string | null;
  input_bitrate_kbps?: number | null;
  input_srt?: SrtStats | null;
  input_peer?: string | null;
  cc_errors: number;
  fps: number;
  dropped_frames: number;
  captions_present: boolean;
  audio_peak_dbfs: number[];
  outputs: Record<string, OutputMetrics>;
  /** Legenda automática (Calíope), quando ligada no canal. */
  auto_captions?: AutoCaptionStats | null;
}

/** Estado da legenda automática no canal. */
export interface AutoCaptionStats {
  /** `iniciando`, `ouvindo`, `parada` ou `nao_instalada`. */
  state: string;
  model: string;
  latency_ms: number;
  rtf: number;
  lines: string[];
  dropped_s: number;
  reason?: string | null;
}

export interface WorkerAlarm {
  code: string;
  output_id?: string;
  message: string;
  since: string;
}

export interface Live {
  state: ChannelState;
  reason?: string;
  since: string;
  metrics?: Metrics;
  pid?: number;
  restarts: number;
  alarms?: WorkerAlarm[];
  current_break?: Break | null;
}

export interface Break {
  event_id: number;
  pts?: number;
  starts_in_ms?: number;
  duration_ms?: number | null;
  auto_return?: boolean;
  since?: string;
}

export interface ChannelSummary {
  id: string;
  name: string;
  type: ChannelType;
  state: ChannelState;
  protected: boolean;
  bitrate_kbps: number;
  active_alarms: number;
  /** O canal gera o programa 1seg (PIP). */
  oneseg?: boolean;
}

export interface Secret {
  set: boolean;
  last4?: string | null;
}

/** Saída como a API devolve (campos por tipo). */
export interface Output {
  id?: string;
  name: string;
  kind: "srt" | "udp" | "rtp" | "hls" | "sdi";
  enabled?: boolean;
  url?: string;
  status?: OutputMetrics;
  [k: string]: unknown;
}

export interface Channel {
  id: string;
  name: string;
  type: ChannelType;
  protected: boolean;
  autostart: boolean;
  input: Record<string, unknown> & { kind: string };
  config: Record<string, unknown>;
  outputs: Output[];
  version: number;
  slate_id?: string | null;
  desired_state: string;
  restart_required: boolean;
  status: Live;
  updated_at: string;
  updated_by?: string | null;
}

export interface Alarm {
  id: string;
  code: string;
  severity: Severity;
  channel_id: string | null;
  channel_name: string | null;
  output_id: string | null;
  opened_at: string;
  cleared_at: string | null;
  duration_s: number | null;
  value: number | null;
  message: string;
  acked_by: string | null;
  acked_at: string | null;
}

export interface AlarmDefinition {
  code: string;
  severity: Severity;
  threshold: number | null;
  persistence_ms: number;
  clear_persistence_ms: number;
  enabled: boolean;
  scope: "channel" | "system";
  description: string;
  updated_at?: string | null;
  updated_by?: string | null;
}

export interface Me {
  kind: "user" | "token";
  user?: {
    id: string;
    username: string;
    display_name: string;
    role: string;
    must_change_password: boolean;
  };
  permissions: string[];
  csrf_token?: string | null;
}

export interface ChannelEvent {
  id: number;
  at: string;
  type: string;
  data: Record<string, unknown>;
}

export const STATE_LABEL: Record<ChannelState, string> = {
  stopped: "Parado",
  starting: "Iniciando",
  on_air: "No ar",
  no_input: "Sem entrada",
  degraded: "Degradado",
  restarting: "Reiniciando",
  stopping: "Parando",
  failed: "Falha",
};

export const SEVERITY_LABEL: Record<Severity, string> = {
  critical: "Crítico",
  major: "Maior",
  minor: "Menor",
  warning: "Aviso",
  info: "Informativo",
};

export const TYPE_LABEL: Record<ChannelType, string> = {
  encoder: "Encoder",
  decoder: "Decoder",
  transcoder: "Transcoder",
};
