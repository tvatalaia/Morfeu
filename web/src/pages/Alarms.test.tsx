import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import Alarms from "./Alarms";
import { mockApi, renderAt } from "../test/harness";

afterEach(() => vi.unstubAllGlobals());

const alarm = {
  id: "a1",
  code: "SEM_ENTRADA",
  severity: "critical",
  channel_id: "c1",
  channel_name: "Atalaia HD",
  output_id: null,
  opened_at: "2026-12-07T10:00:00Z",
  cleared_at: null,
  duration_s: 75,
  value: null,
  message: "Sem sinal na entrada SDI",
  acked_by: null,
  acked_at: null,
};

describe("alarmes", () => {
  it("lista os abertos com severidade em texto e permite marcar como visto", async () => {
    const calls = mockApi((m, p) => {
      if (p === "alarms/active") return { json: { items: [alarm], unacknowledged: 1 } };
      if (m === "POST" && p === "alarms/a1/actions/ack")
        return { json: { ...alarm, acked_by: "op" } };
      return undefined;
    });
    renderAt(<Alarms />, { perms: ["alarm.ack"] });
    expect(await screen.findByText("SEM_ENTRADA")).toBeInTheDocument();
    expect(screen.getByText("Crítico")).toBeInTheDocument();
    expect(screen.getByText("1 alarme ainda não foi visto.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Marcar como visto" }));
    await waitFor(() => expect(calls.some((c) => c.path === "alarms/a1/actions/ack")).toBe(true));
  });

  it("sem permissão de reconhecer, não mostra o botão", async () => {
    mockApi((_m, p) =>
      p === "alarms/active" ? { json: { items: [alarm], unacknowledged: 1 } } : undefined,
    );
    renderAt(<Alarms />);
    expect(await screen.findByText("SEM_ENTRADA")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Marcar como visto" })).toBeNull();
    expect(screen.getByText("Não visto")).toBeInTheDocument();
  });

  it("sem alarmes, diz que está tudo em ordem", async () => {
    mockApi((_m, p) =>
      p === "alarms/active" ? { json: { items: [], unacknowledged: 0 } } : undefined,
    );
    renderAt(<Alarms />);
    expect(await screen.findByText("Nenhum alarme aberto. Tudo em ordem.")).toBeInTheDocument();
  });
});
