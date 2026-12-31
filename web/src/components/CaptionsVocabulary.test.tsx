import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import CaptionsVocabulary from "./CaptionsVocabulary";
import { parseFixes, parseTerms } from "./captionsVocab";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const engine = (installed: boolean) => ({
  installed,
  model: "medium",
  device: "cpu",
  gpu: false,
  vocabulary: { terms: ["Atalaia"], fixes: [["atalaya", "Atalaia"]] },
});

describe("vocabulário da legenda automática", () => {
  it("lê termos e correções, uma por linha", () => {
    expect(parseTerms(" Atalaia \n\nAracaju")).toEqual(["Atalaia", "Aracaju"]);
    expect(parseFixes("ara caju => Aracaju\nsem seta\n => vazio")).toEqual([
      ["ara caju", "Aracaju"],
    ]);
  });

  it("mostra o estado e salva o vocabulário", async () => {
    const calls = mockApi((m, p) => {
      if (m === "GET" && p === "system/captions") return { json: engine(true) };
      if (m === "PUT" && p === "system/captions/vocabulary")
        return { json: { vocabulary: { terms: [], fixes: [] } } };
      return undefined;
    });
    renderAt(<CaptionsVocabulary canEdit />, { perms: ["system.configure"] });
    expect(await screen.findByText("Instalado")).toBeInTheDocument();
    expect(screen.getByText("Processador (sem GPU)")).toBeInTheDocument();
    const fixes = screen.getByLabelText("Correções");
    expect(fixes).toHaveValue("atalaya => Atalaia");
    fireEvent.change(screen.getByLabelText("Nomes da emissora"), {
      target: { value: "Atalaia\nAracaju" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Salvar vocabulário" }));
    expect(await screen.findByText(/Vocabulário salvo/)).toBeInTheDocument();
    const sent = calls.find((c) => c.method === "PUT");
    expect(sent?.body).toEqual({
      terms: ["Atalaia", "Aracaju"],
      fixes: [["atalaya", "Atalaia"]],
    });
  });

  it("sem motor: mostra o comando de instalação e, sem permissão, não salva", async () => {
    mockApi((m, p) =>
      m === "GET" && p === "system/captions" ? { json: engine(false) } : undefined,
    );
    renderAt(<CaptionsVocabulary canEdit={false} />, { perms: ["channel.read"] });
    expect(await screen.findByText("sudo morfeuctl legenda instalar")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Salvar vocabulário" })).toBeNull();
  });
});
