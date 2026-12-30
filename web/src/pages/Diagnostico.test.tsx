import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import Diagnostico from "./Diagnostico";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const checks = {
  items: [
    {
      id: "gpu_uso",
      group: "GPU",
      title: "Uso da GPU por 5 segundos",
      description: "enc = NVENC",
      timeout_s: 15,
    },
    {
      id: "carga",
      group: "Servidor",
      title: "Carga e tempo ligado",
      description: "carga",
      timeout_s: 5,
    },
  ],
};

describe("menu Diagnóstico", () => {
  it("executa uma verificação pelo id e mostra a saída", async () => {
    const calls = mockApi((m, p) => {
      if (m === "GET" && p === "system/diagnostics") return { json: checks };
      if (m === "POST" && p === "system/diagnostics/gpu_uso/run")
        return {
          json: {
            id: "gpu_uso",
            ran_at: "2026-12-29T23:00:00-03:00",
            duration_ms: 5200,
            exit_code: 0,
            output: "# gpu   sm  mem  enc  dec\n    0   12    5   34    0\n",
            truncated: false,
          },
        };
      return undefined;
    });
    renderAt(<Diagnostico />);
    expect(await screen.findByText("Uso da GPU por 5 segundos")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "GPU" })).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "Executar" })[0]);
    const out = await screen.findByLabelText("Saída de Uso da GPU por 5 segundos");
    expect(out.textContent).toContain("enc");
    expect(screen.getByText(/5\.2 s · concluído/)).toBeInTheDocument();
    expect(calls.filter((c) => c.method === "POST").map((c) => c.path)).toEqual([
      "system/diagnostics/gpu_uso/run",
    ]);
  });

  it("mostra erro e comando que não concluiu", async () => {
    mockApi((m, p) => {
      if (m === "GET" && p === "system/diagnostics") return { json: checks };
      if (m === "POST" && p === "system/diagnostics/gpu_uso/run")
        return {
          json: {
            id: "gpu_uso",
            ran_at: "2026-12-29T23:00:00-03:00",
            duration_ms: 10,
            exit_code: null,
            output:
              "comando não encontrado: nvidia-smi (o driver da NVIDIA está instalado no servidor?)",
            truncated: false,
          },
        };
      if (m === "POST" && p === "system/diagnostics/carga/run")
        return {
          status: 409,
          json: { code: "BUSY", title: "Outra verificação está rodando; tente em seguida" },
        };
      return undefined;
    });
    renderAt(<Diagnostico />);
    await screen.findByText("Carga e tempo ligado");
    const [gpu, carga] = screen.getAllByRole("button", { name: "Executar" });
    fireEvent.click(gpu);
    expect(await screen.findByText(/não concluiu/)).toBeInTheDocument();
    fireEvent.click(carga);
    await waitFor(() =>
      expect(screen.getByText(/Outra verificação está rodando/)).toBeInTheDocument(),
    );
  });
});
