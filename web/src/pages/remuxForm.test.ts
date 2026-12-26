import { describe, expect, it } from "vitest";
import { bodyFrom, channelMHz, draftFrom } from "./remuxForm";

describe("re-mux BTS: formulário", () => {
  it("frequência do canal físico como na NIT da Hitachi", () => {
    expect(channelMHz(35)).toBeCloseTo(599.142857, 5);
    expect(channelMHz(22)).toBeCloseTo(521.142857, 5);
    expect(channelMHz(7)).toBeCloseTo(177.142857, 5);
    expect(channelMHz(6)).toBeNull();
    expect(channelMHz(52)).toBeNull();
  });

  it("campos vazios do novo canal ficam como vêm do mux", () => {
    const d = draftFrom();
    Object.assign(d, {
      name: " Itabaiana ",
      outAddress: "10.20.0.5",
      channel: "22",
      area: "1802",
      tsName: "  ",
      outIface: "eth1",
    });
    expect(bodyFrom(d)).toEqual({
      name: "Itabaiana",
      input: { address: "239.10.0.1", port: 5000 },
      output: { address: "10.20.0.5", port: 5000, interface: "eth1" },
      output_rtp: false,
      patch: { channel: 22, area_code: 1802 },
    });
  });
});
