import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { VersionsPanel } from "./Versions";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const versions = {
  installed: "0.1.0+90.gbbb",
  update: {
    checked_at: "2026-12-29T20:00:00-03:00",
    result: "instalada",
    latest: "0.1.0+90.gbbb",
    message: "atualizado",
    backup: "/var/lib/morfeu/backup/atualizacoes/20261229-200000-0.1.0+88.gaaa",
  },
  items: [
    {
      version: "0.1.0+90.gbbb",
      date: "2026-12-29",
      title: "Atualizar sem derrubar o ar",
      improvements: ["Canais fora da API", "Backup antes de cada atualização"],
      installed: true,
    },
    {
      version: "0.1.0+88.gaaa",
      date: "2026-12-28",
      title: "Atualização automática",
      improvements: ["Instala sozinho"],
      installed: false,
    },
  ],
};

describe("versões no menu Melhorias", () => {
  it("mostra a instalada com as melhorias, o backup e as anteriores recolhidas", async () => {
    mockApi((m, p) => (m === "GET" && p === "system/versions" ? { json: versions } : undefined));
    renderAt(<VersionsPanel />);
    expect(await screen.findByText("Atualizar sem derrubar o ar")).toBeInTheDocument();
    expect(screen.getByTitle("Versão instalada neste servidor")).toHaveTextContent("0.1.0+90.gbbb");
    expect(screen.getByText("Backup antes de cada atualização")).toBeInTheDocument();
    expect(screen.getByText(/Versão nova instalada sozinha/)).toBeInTheDocument();
    expect(screen.getByText(/backup antes de instalar em/)).toBeInTheDocument();
    expect(screen.getByText("29/12/2026 · 0.1.0+90.gbbb · instalada")).toBeInTheDocument();
    // a anterior fica dentro de "Versões anteriores"
    const older = screen.getByText("Versões anteriores (1)");
    expect(screen.getByText("Instala sozinho")).not.toBeVisible();
    fireEvent.click(older);
    expect(screen.getByText("Instala sozinho")).toBeVisible();
  });

  it("avisa quando a atualização falhou", async () => {
    mockApi((m, p) =>
      m === "GET" && p === "system/versions"
        ? {
            json: {
              ...versions,
              update: {
                checked_at: "2026-12-29T20:00:00-03:00",
                result: "erro",
                message: "sem internet",
              },
            },
          }
        : undefined,
    );
    renderAt(<VersionsPanel />);
    expect(
      await screen.findByText(/A última tentativa de atualizar falhou: sem internet/),
    ).toBeInTheDocument();
  });
});
