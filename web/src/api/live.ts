/**
 * WebSocket do painel (`/api/v1/ws`, API_SPEC §6): assina tópicos, responde ao ping,
 * reconecta sozinho (1, 2, 4… até 15 s) e, a cada reconexão, avisa para o painel
 * pedir o estado completo por REST de novo.
 */
import { useEffect, useRef, useState, useLayoutEffect } from "react";

export type LiveMessage = { type: string; [k: string]: unknown };

export type Connection = "connecting" | "open" | "closed";

export interface LiveOptions {
  topics: string[];
  onMessage: (m: LiveMessage) => void;
  /** Conectou (ou reconectou): hora de recarregar por REST. */
  onOpen?: () => void;
  /** Para testes. */
  url?: string;
  makeSocket?: (url: string) => WebSocket;
}

export function wsUrl(): string {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${proto}//${window.location.host}/api/v1/ws`;
}

/** Atraso da tentativa `n` (0, 1, 2…): 1, 2, 4, 8, 15, 15… segundos. */
export function backoffMs(n: number): number {
  return Math.min(15_000, 1000 * 2 ** n);
}

export function useLive(opts: LiveOptions): Connection {
  const [conn, setConn] = useState<Connection>("connecting");
  const ref = useRef(opts);
  useLayoutEffect(() => {
    ref.current = opts;
  });
  const topicsKey = opts.topics.join(",");

  useEffect(() => {
    let socket: WebSocket | null = null;
    let attempt = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stopped = false;

    const connect = () => {
      const url = ref.current.url ?? wsUrl();
      socket = ref.current.makeSocket ? ref.current.makeSocket(url) : new WebSocket(url);
      setConn("connecting");
      socket.onopen = () => {
        attempt = 0;
        setConn("open");
        socket?.send(JSON.stringify({ type: "subscribe", topics: topicsKey.split(",") }));
        ref.current.onOpen?.();
      };
      socket.onmessage = (ev) => {
        let m: LiveMessage;
        try {
          m = JSON.parse(String(ev.data)) as LiveMessage;
        } catch {
          return;
        }
        if (m.type === "ping") {
          socket?.send(JSON.stringify({ type: "pong" }));
          return;
        }
        ref.current.onMessage(m);
      };
      socket.onclose = () => {
        if (stopped) return;
        setConn("closed");
        timer = setTimeout(connect, backoffMs(attempt++));
      };
    };
    connect();
    return () => {
      stopped = true;
      clearTimeout(timer);
      socket?.close();
    };
  }, [topicsKey]);

  return conn;
}
