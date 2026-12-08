import { describe, expect, it } from "vitest";
import { DEFAULT_CHANNEL, getPath, planOutputs, setPath } from "./channelForm";

describe("caminhos do formulário de canal", () => {
  it("lê campos aninhados e de listas", () => {
    expect(getPath(DEFAULT_CHANNEL, "config.video.bitrate_kbps")).toBe(12000);
    expect(getPath(DEFAULT_CHANNEL, "config.audio[0].codec")).toBe("aac_lc");
    expect(getPath(DEFAULT_CHANNEL, "outputs[3].srt.port")).toBeUndefined();
  });

  it("grava sem mexer no original e cria o que falta", () => {
    const c = setPath(DEFAULT_CHANNEL, "outputs[0].srt.port", 9001);
    expect(getPath(c, "outputs[0].srt.port")).toBe(9001);
    expect(Array.isArray(c.outputs)).toBe(true);
    expect(DEFAULT_CHANNEL.outputs).toEqual([]);
  });

  it("remove o campo quando o valor é undefined", () => {
    const c = setPath(DEFAULT_CHANNEL, "config.ts.pcr_pid", undefined);
    expect(getPath(c, "config.ts")).not.toHaveProperty("pcr_pid");
  });
});

describe("saídas aplicadas a quente", () => {
  const udp = { id: "o1", name: "Mux", kind: "udp", udp: { address: "239.1.1.1", port: 5000 } };
  const hls = {
    id: "o2",
    name: "Íris",
    kind: "hls",
    hls: { segment_s: 4 },
    url: "/hls/c/o2/master.m3u8",
  };

  it("sem mudança, nada a fazer (a URL de leitura não conta)", () => {
    expect(planOutputs([udp, hls], [udp, { ...hls }])).toEqual({ remove: [], update: [], add: [] });
  });

  it("separa o que sai, o que muda e o que entra", () => {
    const changed = { ...udp, udp: { address: "239.1.1.9", port: 5000 } };
    const novo = { name: "SRT", kind: "srt", srt: { mode: "caller", port: 9000 } };
    expect(planOutputs([udp, hls], [changed, novo])).toEqual({
      remove: ["o2"],
      update: [
        { id: "o1", body: { name: "Mux", kind: "udp", udp: { address: "239.1.1.9", port: 5000 } } },
      ],
      add: [novo],
    });
  });

  it("tirar o BISS de uma saída manda null (JSON Merge Patch)", () => {
    const withBiss = { ...udp, biss: { mode: "1", key: { set: true, last4: "89ab" } } };
    expect(planOutputs([withBiss], [udp]).update[0].body.biss).toBeNull();
  });
});
