/**
 * Tabela de PIDs do MPTS (Lote G, como o ISMUX): rascunho editável de cada canal, o
 * corpo que vai para a API e a aplicação do backup do mux Hitachi.
 */
import type { components } from "../api/schema";

export type Preview = components["schemas"]["MuxPreview"];
export type PreviewChannel = Preview["channels"][number];
export type Backup = components["schemas"]["MuxBackup"];
export type BackupService = Backup["services"][number];
export type MuxMemberIn = components["schemas"]["MuxMemberIn"];
export type MuxView = components["schemas"]["Mux"];

/** Uma linha da tabela de PIDs, como a pessoa edita (campos de texto). */
export interface RowDraft {
  label: string;
  in_pid: number;
  include: boolean;
  out_pid: string;
  tag: string;
}

/** Programa do canal no MPTS: o principal ou o 1seg (PIP). */
export type Program = "main" | "oneseg";

/** Um canal do MPTS em edição. */
export interface MemberDraft {
  channel_id: string;
  program: Program;
  service_id: string;
  service_name: string;
  service_type: number;
  pmt_version: string;
  mode: "offset" | "table";
  /** Deslocamento gravado (edição); na criação o servidor propõe. */
  pid_offset?: number;
  rows: RowDraft[];
}

/** Parâmetros das tabelas do MPTS. */
export interface TablesDraft {
  tsid: string;
  onid: string;
  pat_version: string;
  sdt_version: string;
}

export const TV = 1;
export const ONE_SEG = 192;

const int = (s: string): number | undefined => {
  const t = s.trim();
  if (t === "" || !/^\d+$/.test(t)) return undefined;
  return Number(t);
};

/** Chave do membro: o mesmo canal entra uma vez com cada programa. */
export function memberKey(m: { channel_id: string; program?: Program | null }): string {
  return m.program === "oneseg" ? `${m.channel_id}:oneseg` : m.channel_id;
}

export function emptyMember(channel_id: string, program: Program = "main"): MemberDraft {
  return {
    channel_id,
    program,
    service_id: "",
    service_name: "",
    service_type: program === "oneseg" ? ONE_SEG : TV,
    pmt_version: "",
    mode: "offset",
    rows: [],
  };
}

/** Linhas da tabela a partir dos PIDs do canal; mantém o que já foi editado. */
export function rowsFor(ch: PreviewChannel, current: RowDraft[]): RowDraft[] {
  return ch.pids.map((p) => {
    const old = current.find((r) => r.in_pid === p.pid);
    return (
      old ?? {
        label: p.label,
        in_pid: p.pid,
        include: true,
        out_pid: String(p.pid),
        tag: p.component_tag == null ? "" : String(p.component_tag),
      }
    );
  });
}

/** O que vai para a API (criação, edição ou prévia). */
export function toMemberIn(m: MemberDraft): MuxMemberIn {
  const out: MuxMemberIn = {
    channel_id: m.channel_id,
    program: m.program,
    service_type: m.service_type,
  };
  const sid = int(m.service_id);
  if (sid !== undefined) out.service_id = sid;
  if (m.service_name.trim()) out.service_name = m.service_name.trim();
  const v = int(m.pmt_version);
  if (v !== undefined) out.pmt_version = v;
  if (m.mode === "table") {
    out.routes = m.rows
      .filter((r) => r.include)
      .map((r) => {
        const tag = int(r.tag);
        return {
          in_pid: r.in_pid,
          out_pid: int(r.out_pid) ?? -1,
          ...(tag === undefined ? {} : { component_tag: tag }),
        };
      });
  } else if (m.pid_offset !== undefined) {
    out.pid_offset = m.pid_offset;
  }
  return out;
}

/** Rascunho de um MPTS gravado (edição). */
export function draftsFrom(mux: MuxView): { members: MemberDraft[]; tables: TablesDraft } {
  return {
    tables: {
      tsid: String(mux.tsid),
      onid: String(mux.onid),
      pat_version: String(mux.pat_version ?? 0),
      sdt_version: String(mux.sdt_version ?? 0),
    },
    members: mux.members.map((m) => ({
      channel_id: m.channel_id,
      program: m.program ?? "main",
      service_id: String(m.service_id),
      service_name: m.service_name ?? "",
      service_type: m.service_type,
      pmt_version: m.pmt_version == null ? "" : String(m.pmt_version),
      mode: m.routes ? "table" : "offset",
      pid_offset: m.pid_offset,
      // as linhas vêm da prévia (PIDs do canal); aqui ficam as rotas gravadas
      rows: (m.routes ?? []).map((r) => ({
        label: "",
        in_pid: r.in_pid,
        include: true,
        out_pid: String(r.out_pid),
        tag: r.component_tag == null ? "" : String(r.component_tag),
      })),
    })),
  };
}

/** Junta as rotas gravadas com a lista de PIDs do canal: o que não está nas rotas fica de fora. */
export function mergeSaved(ch: PreviewChannel, saved: RowDraft[]): RowDraft[] {
  return ch.pids.map((p) => {
    const s = saved.find((r) => r.in_pid === p.pid);
    return s
      ? { ...s, label: p.label }
      : {
          label: p.label,
          in_pid: p.pid,
          include: false,
          out_pid: String(p.pid),
          tag: p.component_tag == null ? "" : String(p.component_tag),
        };
  });
}

/**
 * Preenche as linhas que ainda não têm a lista de PIDs do canal (membro novo, ou rotas
 * gravadas sem os nomes). Devolve o mesmo array quando nada muda.
 */
export function fillRows(ms: MemberDraft[], channels: PreviewChannel[]): MemberDraft[] {
  let changed = false;
  const next = ms.map((m) => {
    const ch = channels.find((c) => memberKey(c) === memberKey(m));
    if (!ch) return m;
    if (m.rows.length > 0 && m.rows.every((r) => r.label !== "")) return m;
    changed = true;
    return {
      ...m,
      rows: m.mode === "table" && m.rows.length ? mergeSaved(ch, m.rows) : rowsFor(ch, []),
    };
  });
  return changed ? next : ms;
}

/** Resultado de aplicar o backup. */
export interface Applied {
  members: MemberDraft[];
  tables: TablesDraft;
  /** Diferenças que a pessoa precisa resolver no canal. */
  notes: string[];
  /** Serviço da tabela usado em cada canal (índice em `backup.services`, -1 = nenhum). */
  picked: number[];
}

/**
 * Preenche os canais pela tabela do mux: Service ID, nome, tipo, tabela de PIDs (PMT,
 * vídeo, PCR, áudios e legenda nos PIDs e tags da tabela) e, do MPTS, TSID, ONID e versões.
 * `choice[i]` escolhe o serviço do canal i; sem escolha, casa pelo Service ID do canal ou
 * pela ordem.
 */
export function applyBackup(
  backup: Backup,
  members: MemberDraft[],
  channels: PreviewChannel[],
  choice: (number | undefined)[] = [],
): Applied {
  const used = new Set<number>();
  const picked = members.map((m, i) => {
    const c = choice[i];
    if (c !== undefined) return c;
    const ch = channels.find((x) => memberKey(x) === memberKey(m));
    const bySid = backup.services.findIndex(
      (s, k) => !used.has(k) && ch && s.service_id === ch.service_id,
    );
    const k = bySid >= 0 ? bySid : backup.services.findIndex((_, k) => !used.has(k));
    if (k >= 0) used.add(k);
    return k;
  });
  const notes: string[] = [];
  const out = members.map((m, i) => {
    const s = backup.services[picked[i]];
    const ch = channels.find((x) => memberKey(x) === memberKey(m));
    if (!s || !ch) return m;
    const name = ch.name;
    const audio = s.streams.filter((x) => x.kind === "audio");
    const video = s.streams.find((x) => x.kind === "video");
    const caption = s.streams.find((x) => x.kind === "caption");
    const usedPids = new Set<number>();
    const rows: RowDraft[] = ch.pids.map((p) => {
      let target: { pid: number; tag?: number } | undefined;
      if (p.label === "PMT") target = { pid: s.pmt_pid };
      else if (p.label === "Vídeo" && video) target = { pid: video.pid, tag: video.component_tag };
      else if (p.label === "PCR") target = { pid: s.pcr_pid };
      else if (p.label.startsWith("Áudio ")) {
        const a = audio[Number(p.label.slice(6)) - 1];
        if (a) target = { pid: a.pid, tag: a.component_tag };
      } else if (p.label === "Legenda ABNT" && caption)
        target = { pid: caption.pid, tag: caption.component_tag };
      if (target) usedPids.add(target.pid);
      return {
        label: p.label,
        in_pid: p.pid,
        include: target !== undefined,
        out_pid: String(target?.pid ?? p.pid),
        tag: target?.tag === undefined ? "" : String(target.tag),
      };
    });
    if (ch.pcr_with_video && video && s.pcr_pid !== video.pid) {
      usedPids.add(s.pcr_pid);
      notes.push(
        `${name}: a tabela usa o PCR no PID ${s.pcr_pid}, e no canal o PCR vai junto do vídeo. ` +
          `Ligue o perfil ISDB-Tb no canal com PID do PCR ${s.pcr_pid}.`,
      );
    }
    const missing = s.streams.filter((x) => !usedPids.has(x.pid));
    const ginga = missing.filter((x) => x.kind === "ginga");
    const other = missing.filter((x) => x.kind !== "ginga");
    if (other.length)
      notes.push(
        `${name}: sem correspondente no canal para ${other.map((x) => `${x.name} (PID ${x.pid})`).join(", ")}.`,
      );
    if (ginga.length)
      notes.push(
        `${name}: ${ginga.length} componente(s) de Ginga ficam com o mux da emissora (o Morfeu não gera Ginga).`,
      );
    const dropped = rows.filter((r) => !r.include).map((r) => r.label);
    if (dropped.length) notes.push(`${name}: fora da tabela, não saem: ${dropped.join(", ")}.`);
    return {
      ...m,
      service_id: String(s.service_id),
      service_name: s.name,
      service_type: s.service_type,
      mode: "table" as const,
      rows,
    };
  });
  return {
    members: out,
    tables: {
      tsid: String(backup.network_id),
      onid: String(backup.network_id),
      pat_version: String(backup.pat_version),
      sdt_version: String(backup.sdt_version),
    },
    notes,
    picked,
  };
}

/** Lê os parâmetros das tabelas para a API (só os preenchidos). */
export function tablesIn(t: TablesDraft) {
  const o: { tsid?: number; onid?: number; pat_version?: number; sdt_version?: number } = {};
  for (const k of ["tsid", "onid", "pat_version", "sdt_version"] as const) {
    const v = int(t[k]);
    if (v !== undefined) o[k] = v;
  }
  return o;
}

/**
 * Canal pelo serviço da tabela do mux (perfil ISDB-Tb): Service ID, PMT, PCR, vídeo,
 * áudios (pela ordem das faixas do canal) e legenda ABNT, com as component tags.
 */
export function channelFromService(
  c: Record<string, unknown>,
  s: BackupService,
  setPath: <T>(obj: T, path: string, value: unknown) => T,
): { channel: Record<string, unknown>; notes: string[] } {
  const notes: string[] = [];
  let x = c;
  const put = (p: string, v: unknown) => {
    x = setPath(x, p, v);
  };
  put("config.ts.isdb_tb", true);
  put("config.ts.service_id", s.service_id);
  put("config.ts.pmt_pid", s.pmt_pid);
  put("config.ts.pcr_pid", s.pcr_pid);
  const video = s.streams.find((v) => v.kind === "video");
  if (video) {
    put("config.ts.video_pid", video.pid);
    put("config.ts.video_component_tag", video.component_tag);
  }
  const audio = s.streams.filter((v) => v.kind === "audio");
  const tracks = (((x.config as Record<string, unknown>)?.audio as unknown[]) ?? []).length;
  audio.slice(0, tracks).forEach((a, i) => {
    put(`config.audio[${i}].pid`, a.pid);
    put(`config.audio[${i}].component_tag`, a.component_tag);
  });
  if (audio.length > tracks)
    notes.push(
      `A tabela tem ${audio.length} áudios e o canal tem ${tracks}: para levar os outros (${audio
        .slice(tracks)
        .map((a) => `PID ${a.pid}`)
        .join(", ")}), acrescente faixas na aba Áudio e importe de novo.`,
    );
  if (audio.length < tracks)
    notes.push(
      `O canal tem ${tracks} faixas de áudio e a tabela só ${audio.length}: as que sobram não estão na tabela do mux.`,
    );
  const cc = s.streams.find((v) => v.kind === "caption");
  if (cc) {
    put("config.ts.caption_pid", cc.pid);
    put("config.ts.caption_component_tag", cc.component_tag);
    put("config.captions.passthrough_608_708", true);
    notes.push(
      `Legenda ABNT no PID ${cc.pid}: sai do closed caption que chega na entrada (repasse ligado).`,
    );
  } else {
    put("config.ts.caption_pid", undefined);
    put("config.ts.caption_component_tag", undefined);
  }
  const ginga = s.streams.filter((v) => v.kind === "ginga").length;
  if (ginga)
    notes.push(`${ginga} componente(s) de Ginga ficam com o mux da emissora (o Morfeu não gera).`);
  return { channel: x, notes };
}
