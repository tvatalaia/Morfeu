import { describe, expect, it } from "vitest";
import { DEFAULT_CHANNEL, getPath, setPath } from "./channelForm";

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
