import { describe, expect, it } from "vitest";
import { setPath } from "./channelForm";
import {
  applyBackup,
  channelFromService,
  emptyMember,
  fillRows,
  memberKey,
  mergeSaved,
  rowsFor,
  tablesIn,
  toMemberIn,
  type Backup,
  type PreviewChannel,
} from "./muxTable";

const ch = (id: string, sid: number, pcrWithVideo = true): PreviewChannel => ({
  channel_id: id,
  program: "main",
  name: id.toUpperCase(),
  service_id: sid,
  pcr_with_video: pcrWithVideo,
  pids: [
    { label: "PMT", pid: 256, component_tag: null },
    { label: "Vídeo", pid: 257, component_tag: null },
    { label: "Áudio 1", pid: 258, component_tag: null },
    { label: "SCTE-35", pid: 500, component_tag: null },
  ],
});

const backup: Backup = {
  network_name: "TV ATALAIA",
  network_id: 2305,
  pat_version: 8,
  sdt_version: 8,
  services: [
    {
      name: "TV Atalaia 1SEG",
      service_id: 8248,
      pmt_pid: 8136,
      pcr_pid: 512,
      service_type: 192,
      layer: "A",
      one_seg: true,
      streams: [
        { name: "Video 1SEG", pid: 641, stream_type: 27, component_tag: 129, kind: "video" },
        { name: "Audio 1SEG", pid: 643, stream_type: 17, component_tag: 131, kind: "audio" },
      ],
    },
    {
      name: "TV Atalaia HD",
      service_id: 8224,
      pmt_pid: 257,
      pcr_pid: 768,
      service_type: 1,
      layer: "B",
      one_seg: false,
      streams: [
        { name: "Video", pid: 273, stream_type: 27, component_tag: 0, kind: "video" },
        { name: "Audio 1", pid: 274, stream_type: 17, component_tag: 16, kind: "audio" },
        { name: "Audio 2", pid: 275, stream_type: 17, component_tag: 17, kind: "audio" },
        { name: "CCxB1", pid: 901, stream_type: 11, component_tag: 66, kind: "ginga" },
      ],
    },
  ],
};

describe("tabela de PIDs do MPTS", () => {
  it("monta as linhas pelos PIDs do canal e manda só as incluídas", () => {
    const m = emptyMember("hd");
    m.mode = "table";
    m.rows = rowsFor(ch("hd", 1), []);
    m.rows[1].out_pid = "273";
    m.rows[1].tag = "0";
    m.rows[3].include = false;
    m.service_id = "8224";
    m.service_name = "  TV Atalaia HD ";
    expect(toMemberIn(m)).toEqual({
      channel_id: "hd",
      program: "main",
      service_type: 1,
      service_id: 8224,
      service_name: "TV Atalaia HD",
      routes: [
        { in_pid: 256, out_pid: 256 },
        { in_pid: 257, out_pid: 273, component_tag: 0 },
        { in_pid: 258, out_pid: 258 },
      ],
    });
    // no deslocamento automático, sem rotas e sem deslocamento: o servidor propõe
    expect(toMemberIn(emptyMember("x"))).toEqual({
      channel_id: "x",
      program: "main",
      service_type: 1,
    });
    // o 1seg do mesmo canal: outro membro, tipo dados por padrão
    expect(toMemberIn(emptyMember("x", "oneseg"))).toEqual({
      channel_id: "x",
      program: "oneseg",
      service_type: 192,
    });
    expect(memberKey(emptyMember("x", "oneseg"))).toBe("x:oneseg");
    expect(memberKey(emptyMember("x"))).toBe("x");
  });

  it("rotas gravadas: o que não está nelas aparece desmarcado", () => {
    const rows = mergeSaved(ch("hd", 1), [
      { label: "", in_pid: 257, include: true, out_pid: "273", tag: "0" },
    ]);
    expect(rows.map((r) => [r.label, r.include, r.out_pid])).toEqual([
      ["PMT", false, "256"],
      ["Vídeo", true, "273"],
      ["Áudio 1", false, "258"],
      ["SCTE-35", false, "500"],
    ]);
  });

  it("preenche as linhas quando chegam os PIDs do canal, sem mexer no que já tem nome", () => {
    const fresh = emptyMember("hd");
    const saved = { ...emptyMember("one"), mode: "table" as const };
    saved.rows = [{ label: "", in_pid: 257, include: true, out_pid: "641", tag: "" }];
    const ms = fillRows([fresh, saved], [ch("hd", 1), ch("one", 2)]);
    expect(ms[0].rows).toHaveLength(4);
    expect(ms[1].rows.map((r) => r.include)).toEqual([false, true, false, false]);
    expect(fillRows(ms, [ch("hd", 1), ch("one", 2)])).toBe(ms);
  });

  it("aplica o backup da Hitachi pelo Service ID do canal e aponta as diferenças", () => {
    const members = [emptyMember("hd"), emptyMember("one")];
    const r = applyBackup(backup, members, [ch("hd", 8224), ch("one", 99)]);
    expect(r.picked).toEqual([1, 0]);
    expect(r.tables).toEqual({ tsid: "2305", onid: "2305", pat_version: "8", sdt_version: "8" });
    const hd = r.members[0];
    expect([hd.service_id, hd.service_name, hd.service_type, hd.mode]).toEqual([
      "8224",
      "TV Atalaia HD",
      1,
      "table",
    ]);
    expect(hd.rows.map((x) => [x.label, x.include, x.out_pid, x.tag])).toEqual([
      ["PMT", true, "257", ""],
      ["Vídeo", true, "273", "0"],
      ["Áudio 1", true, "274", "16"],
      ["SCTE-35", false, "500", ""],
    ]);
    expect(r.members[1].service_type).toBe(192);
    expect(r.members[1].rows[1].out_pid).toBe("641");
    const notes = r.notes.join("\n");
    expect(notes).toContain("HD: a tabela usa o PCR no PID 768");
    expect(notes).toContain("HD: sem correspondente no canal para Audio 2 (PID 275)");
    expect(notes).toContain("1 componente(s) de Ginga");
    expect(notes).toContain("HD: fora da tabela, não saem: SCTE-35");
  });

  it("com o PCR próprio no canal, não há aviso de PCR", () => {
    const hd = ch("hd", 8224, false);
    hd.pids.splice(2, 0, { label: "PCR", pid: 300, component_tag: null });
    const r = applyBackup(backup, [emptyMember("hd")], [hd], [1]);
    expect(r.members[0].rows.find((x) => x.label === "PCR")?.out_pid).toBe("768");
    expect(r.notes.join("\n")).not.toContain("PCR no PID");
  });

  it("parâmetros das tabelas: só os preenchidos", () => {
    expect(tablesIn({ tsid: "2305", onid: "", pat_version: "8", sdt_version: "x" })).toEqual({
      tsid: 2305,
      pat_version: 8,
    });
  });

  it("preenche o canal pelo serviço da tabela (perfil ISDB-Tb)", () => {
    const c = {
      config: {
        audio: [{ pid: 258, codec: "aac_lc" }],
        ts: { service_id: 1, pmt_pid: 256, pcr_pid: 257, video_pid: 257, caption_pid: 999 },
        captions: { passthrough_608_708: false },
      },
    };
    const hd = { ...backup.services[1] };
    hd.streams = [
      ...hd.streams,
      { name: "CC", pid: 278, stream_type: 6, component_tag: 48, kind: "caption" },
    ];
    const { channel, notes } = channelFromService(c, hd, setPath);
    const cfg = channel.config as typeof c.config & {
      ts: { isdb_tb: boolean; video_component_tag: number; caption_component_tag: number };
      audio: { pid: number; component_tag: number }[];
    };
    expect(cfg.ts).toMatchObject({
      isdb_tb: true,
      service_id: 8224,
      pmt_pid: 257,
      pcr_pid: 768,
      video_pid: 273,
      video_component_tag: 0,
      caption_pid: 278,
      caption_component_tag: 48,
    });
    expect(cfg.audio[0]).toMatchObject({ pid: 274, component_tag: 16, codec: "aac_lc" });
    expect(cfg.captions.passthrough_608_708).toBe(true);
    expect(notes.join("\n")).toContain("A tabela tem 2 áudios e o canal tem 1");
    expect(notes.join("\n")).toContain("1 componente(s) de Ginga");
    // sem legenda na tabela, o PID de legenda do canal sai
    const one = channelFromService(c, backup.services[0], setPath).channel.config as {
      ts: Record<string, unknown>;
    };
    expect(one.ts.caption_pid).toBeUndefined();
    expect(c.config.ts.service_id).toBe(1);
  });
});
