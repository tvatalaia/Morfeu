import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { AutoCaptionsPanel } from "./ChannelDetail";

describe("painel da legenda automática", () => {
  it("ouvindo: mostra atraso, carga e as últimas linhas", () => {
    render(
      <AutoCaptionsPanel
        a={{
          state: "ouvindo",
          model: "medium",
          latency_ms: 2400,
          rtf: 0.5,
          lines: ["BOA NOITE, ARACAJU"],
          dropped_s: 0,
        }}
      />,
    );
    expect(screen.getByText("Ouvindo")).toBeInTheDocument();
    expect(screen.getByText("2.4 s")).toBeInTheDocument();
    expect(screen.getByText("50% do tempo real")).toBeInTheDocument();
    expect(screen.getByText("BOA NOITE, ARACAJU")).toBeInTheDocument();
  });

  it("parada: mostra o motivo e avisa quando o processador não acompanha", () => {
    render(
      <AutoCaptionsPanel
        a={{
          state: "parada",
          model: "medium",
          latency_ms: 0,
          rtf: 0,
          lines: [],
          dropped_s: 3.5,
          reason: "modelo não encontrado",
        }}
      />,
    );
    expect(screen.getByText("Parada — modelo não encontrado")).toBeInTheDocument();
    expect(screen.getByText("3.5 s para não atrasar")).toBeInTheDocument();
  });
});
