import { screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Cell } from "./Multiview";
import { renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

describe("célula do mosaico", () => {
  it("mostra nome e estado em texto, não só a cor", () => {
    renderAt(
      <Cell
        c={{
          id: "c1",
          name: "Atalaia HD",
          type: "encoder",
          state: "on_air",
          protected: true,
          bitrate_kbps: 12000,
          active_alarms: 0,
        }}
      />,
    );
    const link = screen.getByRole("link", { name: "Atalaia HD, No ar" });
    expect(link).toHaveAttribute("href", "/canais/c1");
    expect(screen.getByText("No ar")).toBeInTheDocument();
    expect(screen.getByText("12.00 Mbit/s")).toBeInTheDocument();
  });

  it("o estado ao vivo do WebSocket vence o da listagem", () => {
    renderAt(
      <Cell
        c={{
          id: "c1",
          name: "Atalaia HD",
          type: "encoder",
          state: "on_air",
          protected: false,
          bitrate_kbps: 0,
          active_alarms: 0,
        }}
        live={{ state: "no_input", since: "2026-12-07T10:00:00Z", restarts: 0 }}
      />,
    );
    expect(screen.getByText("Sem entrada")).toBeInTheDocument();
  });
});
