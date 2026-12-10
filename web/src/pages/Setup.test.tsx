import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Setup } from "./AuthPages";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const hw = (gpus: unknown[]) => ({
  completed: false,
  hardware: {
    emulation: false,
    cpu_cores: 16,
    decklink: [{ device: 0, model: "DeckLink Quad 2", ports: 8 }],
    gpus,
  },
});

describe("assistente de primeira configuração (US-1.1)", () => {
  it("primeiro mostra o hardware encontrado; depois pede o administrador", async () => {
    mockApi((_m, p) =>
      p === "setup"
        ? {
            json: hw([
              {
                index: 0,
                name: "NVIDIA RTX A4000",
                mem_total_mib: 16376,
                driver: "550.54.15",
                nvenc: true,
              },
            ]),
          }
        : undefined,
    );
    renderAt(<Setup />);
    expect(await screen.findByText("DeckLink Quad 2")).toBeInTheDocument();
    expect(screen.getByText("8 portas SDI")).toBeInTheDocument();
    expect(screen.getByText("NVIDIA RTX A4000")).toBeInTheDocument();
    expect(screen.getByText(/16 GiB, driver 550\.54\.15, NVENC disponível/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Senha")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Continuar" }));
    expect(await screen.findByLabelText("Senha")).toBeInTheDocument();
  });

  it("sem GPU nem DeckLink, avisa o que vai faltar mas deixa seguir", async () => {
    mockApi((_m, p) =>
      p === "setup"
        ? { json: { ...hw([]), hardware: { ...hw([]).hardware, decklink: [] } } }
        : undefined,
    );
    renderAt(<Setup />);
    expect(await screen.findByText(/Nenhuma placa DeckLink encontrada/)).toBeInTheDocument();
    expect(screen.getByText(/Nenhuma GPU NVIDIA encontrada/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Continuar" })).toBeEnabled();
  });
});
