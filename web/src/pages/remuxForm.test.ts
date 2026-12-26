import { describe, expect, it } from "vitest";
import {
  bodyFrom,
  channelMHz,
  draftFrom,
  hitachiLayout,
  interleavings,
  layerMbps,
  layoutFromTmcc,
  savedPass,
  segmentsTotal,
  withMode,
} from "./remuxForm";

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

describe("re-mux BTS: transmissão nova", () => {
  it("capacidade das camadas como no servidor", () => {
    const l = hitachiLayout();
    expect(layerMbps(l.guard, l.layers[0])).toBeCloseTo(0.441, 2);
    expect(layerMbps(l.guard, l.layers[1])).toBeCloseTo(11.895, 2);
    expect(layerMbps("1/16", { ...l.layers[1], modulation: "64QAM" })).toBeCloseTo(17.84, 2);
    expect(segmentsTotal(l)).toBe(13);
  });

  it("trocar o modo leva o entrelaçamento para o equivalente", () => {
    const l = withMode(hitachiLayout(), 1);
    expect(l.mode).toBe(1);
    expect(l.layers.map((x) => x.interleaving)).toEqual([8, 8]);
    expect(interleavings(2)).toEqual([0, 2, 4, 8]);
  });

  it("copiar a transmissão que chega: cada camada com o próprio conteúdo", () => {
    const t = hitachiLayout();
    t.layers.forEach((x) => delete x.source);
    expect(layoutFromTmcc(t).layers.map((x) => x.source)).toEqual(["A", "B"]);
  });

  it("manda o layout só se pedido; desmarcar volta a só trocar a NIT", () => {
    const d = draftFrom();
    Object.assign(d, { name: "x", outAddress: "10.0.0.1" });
    expect("layout" in bodyFrom(d)).toBe(false);
    expect(bodyFrom(d, { layout: hitachiLayout() } as never).layout).toBeNull();
    d.rebuild = true;
    expect(bodyFrom(d).layout).toEqual(hitachiLayout());
  });
});

describe("re-mux BTS: saída SRT (H3)", () => {
  it("SRT sem o UDP, senha nova, mantida ou ausente, e o status do Edge", () => {
    const d = draftFrom();
    Object.assign(d, {
      name: "Lagarto",
      transport: "srt",
      srtAddress: " 10.20.0.5 ",
      srtPort: "9000",
      srtLatency: "1500",
      srtPass: "senha-da-retransmissora",
      edgeUrl: " http://10.20.0.5:8090/status ",
    });
    const b = bodyFrom(d);
    expect(b.output).toBeUndefined();
    expect(b.output_srt).toEqual({
      mode: "caller",
      address: "10.20.0.5",
      port: 9000,
      latency_ms: 1500,
      passphrase: { value: "senha-da-retransmissora" },
    });
    expect(b.edge_status_url).toBe("http://10.20.0.5:8090/status");
    // editando com senha salva e campo vazio: mantém
    const prev = {
      output_srt: { mode: "caller", port: 9000, passphrase: { set: true, last4: "sora" } },
    };
    d.srtPass = "";
    expect(bodyFrom(d, prev as never).output_srt?.passphrase).toEqual({ set: true });
    expect(savedPass(prev as never)).toBe("sora");
    // sem senha salva e campo vazio: sem cifra
    expect(bodyFrom(d).output_srt?.passphrase).toBeUndefined();
    // voltar para UDP apaga a saída SRT e o status
    d.transport = "udp";
    d.edgeUrl = "";
    d.outAddress = "10.0.0.9";
    const back = bodyFrom(d, { ...prev, edge_status_url: "http://x/status" } as never);
    expect(back.output_srt).toBeNull();
    expect(back.edge_status_url).toBeNull();
    expect(back.output).toEqual({ address: "10.0.0.9", port: 5000 });
  });
});
