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
});
