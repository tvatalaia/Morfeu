/**
 * Moldura do painel: trilho de navegação, faixa de estado (conexão ao vivo, alarmes
 * abertos, saúde do servidor) e o estado ao vivo compartilhado por todas as telas.
 */
import { useCallback, useMemo, useState, type ReactNode } from "react";
import { LiveCtx, type LiveStore } from "./liveStore";
import { NavLink, Outlet } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { get } from "../api/client";
import { useLive, type LiveMessage } from "../api/live";
import type { Alarm, Live } from "../api/types";
import { useAuth } from "../auth/context";
import "./shell.css";

const NAV: { to: string; label: string; perm?: string }[] = [
  { to: "/", label: "Mosaico" },
  { to: "/alarmes", label: "Alarmes" },
  { to: "/presets", label: "Presets" },
  { to: "/mpts", label: "MPTS" },
  { to: "/remux", label: "Re-mux BTS" },
  { to: "/sistema", label: "Sistema" },
  { to: "/usuarios", label: "Usuários", perm: "user.manage" },
  { to: "/tokens", label: "Tokens", perm: "token.manage" },
  { to: "/auditoria", label: "Auditoria", perm: "audit.read" },
  { to: "/diagnostico", label: "Diagnóstico", perm: "system.configure" },
  { to: "/melhorias", label: "Melhorias" },
];

export function Shell({ children }: { children?: ReactNode }) {
  const { me, can, logout } = useAuth();
  const qc = useQueryClient();
  const [status, setStatus] = useState<Record<string, Live>>({});
  const [events, setEvents] = useState<LiveStore["events"]>([]);

  const onMessage = useCallback(
    (m: LiveMessage) => {
      switch (m.type) {
        case "channel.status": {
          const { type: _t, channel_id, ...live } = m;
          setStatus((s) => ({ ...s, [channel_id as string]: live as unknown as Live }));
          break;
        }
        case "channel.audio": {
          // medidores 5 vezes por segundo: só troca os níveis do estado que já existe
          const id = m.channel_id as string;
          const peaks = m.audio_peak_dbfs as number[];
          setStatus((s) => {
            const cur = s[id];
            if (!cur?.metrics) return s;
            return { ...s, [id]: { ...cur, metrics: { ...cur.metrics, audio_peak_dbfs: peaks } } };
          });
          break;
        }
        case "channel.event":
          setEvents((ev) =>
            [
              {
                id: Date.now(),
                channel_id: m.channel_id as string,
                at: m.at as string,
                type: m.kind as string,
                data: (m.data as Record<string, unknown>) ?? {},
              },
              ...ev,
            ].slice(0, 200),
          );
          break;
        case "alarm.opened":
        case "alarm.cleared":
          void qc.invalidateQueries({ queryKey: ["alarms"] });
          void qc.invalidateQueries({ queryKey: ["channels"] });
          break;
        case "config.changed":
          void qc.invalidateQueries({ queryKey: ["channels"] });
          void qc.invalidateQueries({ queryKey: ["channel", m.object_id] });
          break;
      }
    },
    [qc],
  );

  const connection = useLive({
    topics: ["channels.status", "channels.events", "alarms", "config"],
    onMessage,
    onOpen: () => void qc.invalidateQueries(),
  });

  const alarms = useQuery({
    queryKey: ["alarms", "active"],
    queryFn: () => get<{ items: Alarm[]; unacknowledged: number }>("alarms/active"),
    refetchInterval: 30_000,
  });
  const health = useQuery({
    queryKey: ["health"],
    queryFn: () =>
      get<{
        cpu_pct: number | null;
        mem_pct: number | null;
        disk_pct: number | null;
        temp_c: number | null;
      }>("system/health"),
    refetchInterval: 5_000,
  });

  const store = useMemo(() => ({ connection, status, events }), [connection, status, events]);
  const open = alarms.data?.items ?? [];
  const critical = open.filter((a) => a.severity === "critical").length;

  return (
    <LiveCtx.Provider value={store}>
      <div className="shell">
        <nav className="rail" aria-label="Principal">
          <div className="brand">Morfeu</div>
          {NAV.filter((n) => !n.perm || can(n.perm)).map((n) => (
            <NavLink key={n.to} to={n.to} end={n.to === "/"} className="rail-link">
              {n.label}
              {n.to === "/alarmes" && open.length > 0 && (
                <span className={critical ? "count critical" : "count"}>{open.length}</span>
              )}
            </NavLink>
          ))}
          <div className="rail-foot">
            <span className="muted">{me?.user?.display_name ?? "—"}</span>
            <button className="btn ghost" onClick={() => void logout()}>
              Sair
            </button>
          </div>
        </nav>
        <div className="main">
          <header className="strip">
            {connection !== "open" && (
              <div className="offline" role="status">
                {connection === "connecting"
                  ? "Conectando ao servidor…"
                  : "Sem conexão com o servidor. Os dados na tela podem estar desatualizados; tentando de novo."}
              </div>
            )}
            <div className="strip-items">
              <span>
                Alarmes abertos: <strong className="num">{open.length}</strong>
                {alarms.data && alarms.data.unacknowledged > 0 && (
                  <span className="muted"> ({alarms.data.unacknowledged} sem reconhecimento)</span>
                )}
              </span>
              <Gauge label="CPU" value={health.data?.cpu_pct} unit="%" />
              <Gauge label="Memória" value={health.data?.mem_pct} unit="%" />
              <Gauge label="Disco" value={health.data?.disk_pct} unit="%" />
              <Gauge label="Temperatura" value={health.data?.temp_c} unit="°C" warn={80} />
            </div>
          </header>
          <main className="content">{children ?? <Outlet />}</main>
        </div>
      </div>
    </LiveCtx.Provider>
  );
}

function Gauge({
  label,
  value,
  unit,
  warn = 85,
}: {
  label: string;
  value?: number | null;
  unit: string;
  warn?: number;
}) {
  const hot = value !== null && value !== undefined && value >= warn;
  return (
    <span className={hot ? "gauge hot" : "gauge"}>
      {label}{" "}
      <span className="num">{value === null || value === undefined ? "—" : value.toFixed(0)}</span>
      {unit}
      {hot && <span className="sr-hot"> (alto)</span>}
    </span>
  );
}
