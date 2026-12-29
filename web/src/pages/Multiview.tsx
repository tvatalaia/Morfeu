/**
 * Mosaico (US-9.1): cada canal é uma célula de multiviewer — a imagem ao vivo, os
 * medidores de áudio ao lado e, embaixo, a régua de identificação (UMD) com o nome e o
 * tally, como no monitor da sala de controle.
 */
import { useEffect, useState } from "react";
import { Link, useNavigate } from "react-router";
import { useQuery } from "@tanstack/react-query";
import { get } from "../api/client";
import { STATE_LABEL, TYPE_LABEL, type ChannelSummary, type Live } from "../api/types";
import { useLiveStore } from "../components/liveStore";
import { useCriticalAlert, useSoundPreference } from "../components/criticalAlert";
import type { Alarm } from "../api/types";
import { Meter } from "../components/ui";
import { fmtKbps } from "../components/format";
import { useAuth } from "../auth/context";
import { VersionsPanel } from "../components/Versions";
import "./multiview.css";

/** Miniatura renovada a cada 2 s enquanto o canal está no ar. */
export function Thumb({ id, running, name }: { id: string; running: boolean; name: string }) {
  const [tick, setTick] = useState(0);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!running) return;
    // o worker grava uma miniatura por segundo (US-9.1: atualizar pelo menos 1 vez por segundo)
    const t = setInterval(() => setTick((x) => x + 1), 1000);
    return () => clearInterval(t);
  }, [running]);
  if (!running || failed) {
    return <div className="thumb-empty">{running ? "Sem imagem ainda" : "Fora do ar"}</div>;
  }
  return (
    <img
      className="thumb"
      src={`/api/v1/channels/${id}/thumbnail.jpg?t=${tick}`}
      alt={`Imagem ao vivo de ${name}`}
      onError={() => setFailed(true)}
      onLoad={() => setFailed(false)}
    />
  );
}

export function Cell({ c, live }: { c: ChannelSummary; live?: Live }) {
  const state = live?.state ?? c.state;
  const running = state !== "stopped" && state !== "failed";
  const m = live?.metrics;
  const bitrate = m
    ? Object.values(m.outputs).reduce((a, o) => a + o.bitrate_kbps, 0)
    : c.bitrate_kbps;
  const peaks = m?.audio_peak_dbfs ?? [];
  const alarms = live?.alarms?.length ?? c.active_alarms;
  return (
    <Link
      to={`/canais/${c.id}`}
      className={`cell cell-${state}`}
      aria-label={`${c.name}, ${STATE_LABEL[state]}`}
    >
      <div className="cell-picture">
        <Thumb id={c.id} running={running} name={c.name} />
        {peaks.length > 0 && (
          <div className="cell-meters">
            {peaks.slice(0, 4).map((p, i) => (
              <Meter key={i} dbfs={p} label={String(i + 1)} />
            ))}
          </div>
        )}
        {live?.current_break && <div className="cell-break">Break em andamento</div>}
      </div>
      <div className="umd">
        <span className="umd-lamp" aria-hidden="true" />
        <span className="umd-name">{c.name}</span>
        <span className="umd-state">{STATE_LABEL[state]}</span>
      </div>
      <div className="cell-facts">
        <span>{TYPE_LABEL[c.type]}</span>
        <span className="num">{running ? fmtKbps(bitrate) : "—"}</span>
        {m?.input_format && <span className="num">{m.input_format}</span>}
        {alarms > 0 && (
          <span className="cell-alarms">{alarms === 1 ? "1 alarme" : `${alarms} alarmes`}</span>
        )}
        {c.protected && <span title="Canal protegido">Protegido</span>}
      </div>
    </Link>
  );
}

export default function Multiview() {
  const { can } = useAuth();
  const nav = useNavigate();
  const { status } = useLiveStore();
  const q = useQuery({
    queryKey: ["channels"],
    queryFn: () => get<{ items: ChannelSummary[] }>("channels"),
    refetchInterval: 15_000,
  });
  const alarms = useQuery({
    queryKey: ["alarms", "active"],
    queryFn: () => get<{ items: Alarm[]; unacknowledged: number }>("alarms/active"),
  });
  const [sound, setSound] = useSoundPreference();
  useCriticalAlert(alarms.data?.items, sound);
  const items = q.data?.items ?? [];
  const onAir = items.filter((c) => (status[c.id]?.state ?? c.state) === "on_air").length;
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Mosaico</h1>
          <p className="muted">
            {items.length === 0
              ? "Nenhum canal cadastrado."
              : `${onAir} de ${items.length} ${items.length === 1 ? "canal" : "canais"} no ar.`}
          </p>
        </div>
        <label className="toggle">
          <input type="checkbox" checked={sound} onChange={(e) => setSound(e.target.checked)} />
          Alerta sonoro em alarme crítico
        </label>
        {can("channel.write") && (
          <button className="btn primary" onClick={() => nav("/canais/novo")}>
            Novo canal
          </button>
        )}
      </div>
      {q.isError && <div className="notice error">Não foi possível carregar os canais.</div>}
      {items.length === 0 && q.isSuccess && can("channel.write") && (
        <div className="notice info">
          Crie o primeiro canal: escolha a entrada SDI ou de rede, a codificação e os destinos.
        </div>
      )}
      {items.length > 0 && (
        <div className="mosaic">
          {items.map((c) => (
            <Cell key={c.id} c={c} live={status[c.id]} />
          ))}
        </div>
      )}
      <VersionsPanel />
    </>
  );
}
