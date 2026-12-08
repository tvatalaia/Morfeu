import { act, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AuthCtx } from "../auth/context";
import { fakeAuth, mockApi } from "../test/harness";
import { Shell } from "./Shell";
import { useLiveStore } from "./liveStore";

class FakeSocket {
  static last: FakeSocket;
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  constructor() {
    FakeSocket.last = this;
  }
  send() {}
  close() {}
}

function Probe() {
  const { status } = useLiveStore();
  return <p>nível: {status.c1?.metrics?.audio_peak_dbfs.join(",") ?? "nenhum"}</p>;
}

afterEach(() => vi.unstubAllGlobals());

describe("estado ao vivo no painel", () => {
  it("os níveis de áudio de 5 em 5 por segundo atualizam só os medidores", () => {
    mockApi(() => ({ json: {} }));
    vi.stubGlobal("WebSocket", FakeSocket);
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AuthCtx.Provider value={fakeAuth(["channel.read"])}>
          <MemoryRouter>
            <Shell>
              <Probe />
            </Shell>
          </MemoryRouter>
        </AuthCtx.Provider>
      </QueryClientProvider>,
    );
    const ws = FakeSocket.last;
    act(() => ws.onopen?.());
    act(() =>
      ws.onmessage?.({
        data: JSON.stringify({
          type: "channel.status",
          channel_id: "c1",
          state: "on_air",
          metrics: { fps: 29.97, audio_peak_dbfs: [-20, -22], outputs: {} },
        }),
      }),
    );
    expect(screen.getByText("nível: -20,-22")).toBeInTheDocument();
    act(() =>
      ws.onmessage?.({
        data: JSON.stringify({
          type: "channel.audio",
          channel_id: "c1",
          audio_peak_dbfs: [-8, -9],
        }),
      }),
    );
    expect(screen.getByText("nível: -8,-9")).toBeInTheDocument();
  });
});
