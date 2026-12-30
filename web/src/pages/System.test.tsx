import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import System from "./System";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const detected = {
  sdi_ports: [
    {
      id: "decklink:0:0",
      model: "DeckLink Mini Recorder",
      present: true,
      used_by: null,
      input: true,
      output: false,
    },
    {
      id: "decklink:1:0",
      model: "DeckLink Mini Monitor",
      present: true,
      used_by: null,
      input: false,
      output: true,
    },
  ],
  probe: { found: 2, plugin: true, error: null },
};

describe("portas SDI na tela Sistema", () => {
  it("detecta as placas e mostra entrada e saída", async () => {
    const calls = mockApi((m, p) => {
      if (m === "GET" && p === "system/hardware") return { json: { sdi_ports: [] } };
      if (m === "POST" && p === "system/hardware/detect") return { json: detected };
      return undefined;
    });
    renderAt(<System />, { perms: ["system.configure", "channel.read"] });
    fireEvent.click(await screen.findByRole("button", { name: "Detectar placas" }));
    expect(await screen.findByText("2 portas encontradas.")).toBeInTheDocument();
    expect(screen.getByText("DeckLink Mini Recorder")).toBeInTheDocument();
    expect(screen.getByText("Entrada")).toBeInTheDocument();
    expect(screen.getByText("Saída")).toBeInTheDocument();
    expect(calls.some((c) => c.method === "POST" && c.path === "system/hardware/detect")).toBe(
      true,
    );
  });

  it("sem placa: manda conferir o driver no Diagnóstico", async () => {
    mockApi((m, p) => {
      if (m === "GET" && p === "system/hardware") return { json: { sdi_ports: [] } };
      if (m === "POST" && p === "system/hardware/detect")
        return { json: { sdi_ports: [], probe: { found: 0, plugin: true, error: null } } };
      return undefined;
    });
    renderAt(<System />, { perms: ["system.configure", "channel.read"] });
    fireEvent.click(await screen.findByRole("button", { name: "Detectar placas" }));
    expect(await screen.findByText(/Diagnóstico → Placas DeckLink/)).toBeInTheDocument();
  });
});
