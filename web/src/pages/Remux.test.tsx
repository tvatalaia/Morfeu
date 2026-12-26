import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import RemuxPage from "./Remux";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const remux = {
  id: "r1",
  name: "Retransmissora Itabaiana",
  input: { address: "239.10.0.1", port: 5000 },
  output: { address: "10.20.0.5", port: 6000 },
  output_rtp: true,
  patch: { channel: 22, area_code: 1802 },
  frequency_hz: 521142857,
  desired_state: "running",
  version: 2,
  status: {
    state: "running",
    restarts: 0,
    stats: {
      in_mbps: 32.51,
      out_mbps: 32.51,
      receiving: true,
      not_bts: false,
      input_rtp: false,
      packets: 174080,
      nit_sections: 40,
      nit_overflow: 0,
      nit_dropped: 0,
      parity: true,
      nit_in: {
        network_id: 2305,
        version: 8,
        channel: 35,
        frequency_hz: 599142857,
        area_code: 1803,
        remote_control_key: 8,
        ts_name: "TV ATALAIA",
        network_name: "TV ATALAIA",
      },
      nit_out: {
        network_id: 2305,
        version: 8,
        channel: 22,
        frequency_hz: 521142857,
        area_code: 1802,
        remote_control_key: 8,
        ts_name: "TV ATALAIA",
        network_name: "TV ATALAIA",
      },
    },
  },
};

describe("Re-mux BTS", () => {
  it("mostra o de/para da NIT lido do sinal", async () => {
    mockApi((m, p) => (p === "remuxes" && m === "GET" ? { json: { items: [remux] } } : undefined));
    renderAt(<RemuxPage />, { perms: ["preset.write", "channel.start_stop"] });
    expect(await screen.findByText("Retransmissora Itabaiana")).toBeInTheDocument();
    expect(screen.getByText(/entrada 32.51 Mb\/s/)).toBeInTheDocument();
    expect(screen.getByText("599,142857 MHz")).toBeInTheDocument();
    expect(screen.getByText("521,142857 MHz")).toBeInTheDocument();
    expect(screen.getByText("1802")).toBeInTheDocument();
    expect(screen.getByText(/40 NIT reescritas · paridade RS/)).toBeInTheDocument();
  });

  it("cria com o canal novo e mostra a frequência enquanto digita", async () => {
    const calls = mockApi((m, p) =>
      p === "remuxes" && m === "GET"
        ? { json: { items: [] } }
        : p === "remuxes" && m === "POST"
          ? { status: 201, json: remux }
          : undefined,
    );
    renderAt(<RemuxPage />, { perms: ["preset.write"] });
    fireEvent.click(await screen.findByRole("button", { name: "Novo re-mux" }));
    fireEvent.change(screen.getByLabelText("Nome"), { target: { value: "Itabaiana" } });
    fireEvent.change(screen.getByLabelText("IP de destino"), { target: { value: "10.20.0.5" } });
    fireEvent.change(screen.getByLabelText("Canal físico"), { target: { value: "22" } });
    expect(screen.getByText("Frequência: 521,142857 MHz")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Código de área"), { target: { value: "1802" } });
    fireEvent.click(screen.getByLabelText("Enviar com cabeçalho RTP"));
    fireEvent.click(screen.getByRole("button", { name: "Criar re-mux" }));
    await waitFor(() => expect(calls.some((c) => c.method === "POST")).toBe(true));
    expect(calls.find((c) => c.method === "POST")!.body).toEqual({
      name: "Itabaiana",
      input: { address: "239.10.0.1", port: 5000 },
      output: { address: "10.20.0.5", port: 5000 },
      output_rtp: true,
      patch: { channel: 22, area_code: 1802 },
    });
  });

  it("edita a transmissão: capacidade ao vivo, aviso de excesso e copiar o que chega", async () => {
    const tmcc = {
      mode: 3,
      guard: "1/16",
      partial: true,
      layers: [
        { segments: 1, modulation: "QPSK", code_rate: "2/3", interleaving: 2 },
        { segments: 12, modulation: "16QAM", code_rate: "3/4", interleaving: 2 },
      ],
    };
    const r = {
      ...remux,
      status: {
        ...remux.status,
        stats: {
          ...remux.status.stats,
          tmcc_in: tmcc,
          input_layers: [
            { layer: "A", in_mbps: 0.3, dropped: 0 },
            { layer: "B", in_mbps: 8.93, dropped: 0 },
          ],
        },
      },
    };
    const calls = mockApi((m, p) =>
      p === "remuxes" && m === "GET"
        ? { json: { items: [r] } }
        : p === "remuxes/r1" && m === "PATCH"
          ? { json: r }
          : undefined,
    );
    renderAt(<RemuxPage />, { perms: ["preset.write"] });
    fireEvent.click(await screen.findByRole("button", { name: "Editar" }));
    fireEvent.click(screen.getByLabelText("Mudar modulação e camadas"));
    expect(screen.getByText(/Leva 11,9 Mbit\/s · a camada B chega com 8,93/)).toBeInTheDocument();
    const mods = screen.getAllByLabelText("Modulação");
    fireEvent.change(mods[1], { target: { value: "QPSK" } });
    fireEvent.change(screen.getAllByLabelText("Código (FEC)")[1], { target: { value: "1/2" } });
    expect(screen.getByText(/o excesso seria descartado/)).toBeInTheDocument();
    fireEvent.change(screen.getAllByLabelText("Segmentos")[1], { target: { value: "11" } });
    expect(screen.getByText(/12 de 13 segmentos/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Copiar a transmissão que está chegando" }));
    expect(screen.getByText(/13 de 13 segmentos/)).toBeInTheDocument();
    fireEvent.change(screen.getAllByLabelText("Modulação")[1], { target: { value: "64QAM" } });
    expect(screen.getByText(/Leva 17,84 Mbit\/s/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Salvar" }));
    await waitFor(() => expect(calls.some((c) => c.method === "PATCH")).toBe(true));
    const body = calls.find((c) => c.method === "PATCH")!.body as { layout: typeof tmcc };
    expect(body.layout.layers[1]).toEqual({
      segments: 12,
      modulation: "64QAM",
      code_rate: "3/4",
      interleaving: 2,
      source: "B",
    });
  });

  it("no ar remontando, mostra o uso de cada camada", async () => {
    const layout = {
      mode: 3,
      guard: "1/16",
      partial: true,
      layers: [
        { segments: 1, modulation: "QPSK", code_rate: "2/3", interleaving: 2, source: "A" },
        { segments: 12, modulation: "64QAM", code_rate: "3/4", interleaving: 2, source: "B" },
      ],
    };
    const r = {
      ...remux,
      layout,
      capacity_mbps: [0.44, 17.84],
      status: {
        ...remux.status,
        stats: {
          ...remux.status.stats,
          rebuilt: true,
          layers: [
            { layer: "A", in_mbps: 0, capacity_mbps: 0.44, out_mbps: 0, dropped: 0 },
            { layer: "B", in_mbps: 8.93, capacity_mbps: 17.84, out_mbps: 8.93, dropped: 0 },
          ],
        },
      },
    };
    mockApi((m, p) => (p === "remuxes" && m === "GET" ? { json: { items: [r] } } : undefined));
    renderAt(<RemuxPage />, { perms: [] });
    expect(await screen.findByText("17,84")).toBeInTheDocument();
    expect(screen.getByText("12 seg · 64QAM 3/4 · TI 2")).toBeInTheDocument();
  });

  it("cria com saída SRT e mostra o enlace até a retransmissora", async () => {
    const r = {
      ...remux,
      output_srt: {
        mode: "caller",
        address: "10.20.0.5",
        port: 9000,
        latency_ms: 1500,
        passphrase: { set: true, last4: "sora" },
      },
      edge_status_url: "http://10.20.0.5:8090/status",
      edge: {
        reachable: true,
        checked_at: "2026-12-26T18:00:00Z",
        stats: {
          name: "Lagarto",
          uptime_s: 3600,
          receiving: true,
          not_bts: false,
          in_mbps: 32.6,
          out_mbps: 32.51,
          packets: 1000,
          tsp_gaps: 0,
          tsp_gaps_last: 0,
          srt: {
            connected: true,
            rtt_ms: 18,
            rate_mbps: 32.6,
            packets: 1,
            lost: 120,
            retransmitted: 120,
            dropped: 0,
            loss_pct: 0.2,
          },
        },
      },
      status: {
        ...remux.status,
        stats: {
          ...remux.status.stats,
          srt: {
            connected: true,
            rtt_ms: 18.5,
            rate_mbps: 33.1,
            packets: 1,
            lost: 121,
            retransmitted: 121,
            dropped: 0,
            loss_pct: 0.2,
          },
        },
      },
    };
    const calls = mockApi((m, p) =>
      p === "remuxes" && m === "GET"
        ? { json: { items: [r] } }
        : p === "remuxes" && m === "POST"
          ? { status: 201, json: r }
          : undefined,
    );
    renderAt(<RemuxPage />, { perms: ["preset.write"] });
    expect(await screen.findByText(/SRT 10.20.0.5:9000/)).toBeInTheDocument();
    expect(screen.getByText(/Conectado · 33,1 Mb\/s · RTT 18,5 ms/)).toBeInTheDocument();
    expect(screen.getByText("Entregando 32,51 Mb/s ao transmissor")).toBeInTheDocument();
    expect(screen.getByText("Retransmissora (Lagarto)")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Novo re-mux" }));
    fireEvent.change(screen.getByLabelText("Nome"), { target: { value: "Lagarto" } });
    fireEvent.click(screen.getByLabelText(/SRT até o Morfeu Edge/));
    fireEvent.change(screen.getByLabelText("IP da retransmissora"), {
      target: { value: "10.20.0.5" },
    });
    fireEvent.change(screen.getByLabelText("Senha (AES)"), {
      target: { value: "senha-da-retransmissora" },
    });
    fireEvent.change(screen.getByLabelText("Status do Edge"), {
      target: { value: "http://10.20.0.5:8090/status" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Criar re-mux" }));
    await waitFor(() => expect(calls.some((c) => c.method === "POST")).toBe(true));
    const body = calls.find((c) => c.method === "POST")!.body as Record<string, unknown>;
    expect(body.output).toBeUndefined();
    expect(body.output_srt).toEqual({
      mode: "caller",
      address: "10.20.0.5",
      port: 9000,
      latency_ms: 1000,
      passphrase: { value: "senha-da-retransmissora" },
    });
    expect(body.edge_status_url).toBe("http://10.20.0.5:8090/status");
  });
});
