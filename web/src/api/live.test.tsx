import { act, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { backoffMs, useLive, type LiveMessage } from "./live";

class FakeSocket {
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  send(s: string) {
    this.sent.push(s);
  }
  close() {}
}

describe("conexão ao vivo", () => {
  it("espera 1, 2, 4… até 15 s entre tentativas", () => {
    expect([0, 1, 2, 3, 4, 5].map(backoffMs)).toEqual([1000, 2000, 4000, 8000, 15000, 15000]);
  });

  it("assina os tópicos, responde ao ping e repassa as mensagens", () => {
    const sockets: FakeSocket[] = [];
    const got: LiveMessage[] = [];
    function Probe() {
      const c = useLive({
        topics: ["alarms", "config"],
        onMessage: (m) => got.push(m),
        url: "ws://teste",
        makeSocket: () => {
          const s = new FakeSocket();
          sockets.push(s);
          return s as unknown as WebSocket;
        },
      });
      return <p>{c}</p>;
    }
    render(<Probe />);
    const s = sockets[0];
    act(() => s.onopen?.());
    expect(screen.getByText("open")).toBeInTheDocument();
    expect(JSON.parse(s.sent[0])).toEqual({ type: "subscribe", topics: ["alarms", "config"] });
    act(() => s.onmessage?.({ data: '{"type":"ping"}' }));
    expect(JSON.parse(s.sent[1])).toEqual({ type: "pong" });
    act(() => s.onmessage?.({ data: '{"type":"alarm.opened","code":"SEM_ENTRADA"}' }));
    expect(got).toEqual([{ type: "alarm.opened", code: "SEM_ENTRADA" }]);
  });

  it("reconecta depois de cair", () => {
    vi.useFakeTimers();
    const sockets: FakeSocket[] = [];
    function Probe() {
      return (
        <p>
          {useLive({
            topics: ["alarms"],
            onMessage: () => {},
            makeSocket: () => {
              const s = new FakeSocket();
              sockets.push(s);
              return s as unknown as WebSocket;
            },
          })}
        </p>
      );
    }
    render(<Probe />);
    act(() => sockets[0].onclose?.());
    expect(screen.getByText("closed")).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(1000));
    expect(sockets).toHaveLength(2);
    vi.useRealTimers();
  });
});
