import { describe, expect, it } from "vitest";
import { defaultOneseg, pidText } from "./oneseg";

describe("1seg no formulário", () => {
  it("mostra o PID em decimal e hexadecimal", () => {
    expect(pidText(641)).toBe("641 (0x0281)");
    expect(pidText(8136)).toBe("8136 (0x1FC8)");
    expect(pidText(undefined)).toBe("");
  });

  it("começa como a tabela da Hitachi e o Kyrion", () => {
    const o = defaultOneseg({
      config: { ts: { service_id: 8224, service_name: "TV Atalaia", caption_pid: 278 } },
    });
    expect(o).toMatchObject({
      service_id: 8248,
      service_name: "TV Atalaia 1SEG",
      pmt_pid: 8136,
      video_pid: 641,
      pcr_pid: 512,
      audio_pid: 643,
      caption_pid: 530,
      audio_codec: "he_aac_v2",
      width: 320,
      height: 180,
    });
    // sem legenda no principal, o 1seg também começa sem
    expect(defaultOneseg({ config: { ts: { service_id: 1 } } }).caption_pid).toBeUndefined();
  });
});
