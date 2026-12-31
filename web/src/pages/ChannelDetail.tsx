/**
 * Detalhe do canal (US-9.1, US-10.2, US-6.2): imagem, medidores, estatísticas, saídas,
 * alarmes e o log de eventos; iniciar, parar com confirmação pelo nome, aplicar a
 * configuração nova e inserir breaks.
 */
import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { del, errorText, get, post } from "../api/client";
import {
  TYPE_LABEL,
  type AutoCaptionStats,
  type Channel,
  type ChannelEvent,
  type Live,
} from "../api/types";
import { useAuth } from "../auth/context";
import { useLiveStore } from "../components/liveStore";
import { Confirm, ConfirmByName, ErrorNotice, Meter, Tally, TextField } from "../components/ui";
import { fmtKbps, fmtTime } from "../components/format";
import { Thumb } from "./Multiview";
import "./detail.css";

const EVENT_LABEL: Record<string, string> = {
  alarm_raised: "Alarme abriu",
  alarm_cleared: "Alarme fechou",
  scte35_out: "Saída para o break",
  scte35_in: "Volta ao programa",
  scte35_relayed: "Break repassado da entrada",
  srt_peer_connected: "SRT conectado",
  srt_peer_rejected: "Conexão SRT recusada",
  srt_disconnected: "SRT desconectado",
  input_format_changed: "Formato de entrada mudou",
  hls_disk_purge: "Limpeza do disco do HLS",
};

function describe(e: { type: string; data: Record<string, unknown> }): string {
  const d = e.data;
  const parts = [
    d.code,
    d.message,
    d.ip,
    d.reason,
    d.format,
    d.event_id !== undefined ? `evento ${d.event_id}` : null,
  ]
    .filter((x) => x !== undefined && x !== null && x !== "")
    .map(String);
  return parts.join(" — ");
}

/** Quedas da conexão SRT na última hora, em texto. */
function drops(n: number | undefined): string {
  const v = n ?? 0;
  if (v === 0) return "nenhuma queda na última hora";
  return v === 1 ? "1 queda na última hora" : `${v} quedas na última hora`;
}

export default function ChannelDetail() {
  const { id = "" } = useParams();
  const nav = useNavigate();
  const qc = useQueryClient();
  const { can } = useAuth();
  const { status, events: liveEvents } = useLiveStore();
  const ch = useQuery({ queryKey: ["channel", id], queryFn: () => get<Channel>(`channels/${id}`) });
  const ev = useQuery({
    queryKey: ["channel", id, "events"],
    queryFn: () => get<{ items: ChannelEvent[] }>(`channels/${id}/events?limit=50`),
  });
  const [stopOpen, setStopOpen] = useState(false);
  const [applyOpen, setApplyOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [actionErr, setActionErr] = useState<unknown>(null);

  const c = ch.data;
  const live: Live | undefined = status[id] ?? c?.status;
  const events = useMemo(() => {
    const mine = liveEvents.filter((e) => e.channel_id === id);
    const known = ev.data?.items ?? [];
    const newest = known[0]?.at ?? "";
    return [...mine.filter((e) => e.at > newest), ...known].slice(0, 80);
  }, [liveEvents, ev.data, id]);

  if (ch.isError) return <div className="notice error">{errorText(ch.error)}</div>;
  if (!c || !live) return <p className="muted">Carregando…</p>;

  const state = live.state;
  const running = state !== "stopped" && state !== "failed";
  const m = live.metrics;
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["channel", id] });
    void qc.invalidateQueries({ queryKey: ["channels"] });
  };
  const act = async (fn: () => Promise<unknown>) => {
    setActionErr(null);
    try {
      await fn();
      refresh();
    } catch (e) {
      setActionErr(e);
    }
  };
  const canStop = can("channel.start_stop") && (!c.protected || can("channel.stop_protected"));
  const outputsOn = c.outputs.filter((o) => o.enabled !== false).length;
  const scte = (c.config.scte as { manual?: boolean } | undefined)?.manual;

  return (
    <>
      <div className="page-head">
        <div>
          <p className="muted">
            <Link to="/">Mosaico</Link> / {TYPE_LABEL[c.type]}
          </p>
          <h1>{c.name}</h1>
          <Tally state={state} />
          {live.reason && <span className="muted"> {live.reason}</span>}
        </div>
        <div className="row">
          {!running && can("channel.start_stop") && (
            <button
              className="btn primary"
              onClick={() => act(() => post(`channels/${id}/actions/start`))}
            >
              Iniciar
            </button>
          )}
          {running && canStop && (
            <button className="btn danger" onClick={() => setStopOpen(true)}>
              Parar
            </button>
          )}
          {running && canStop && (
            <button
              className="btn"
              onClick={() => act(() => post(`channels/${id}/actions/restart`))}
            >
              Reiniciar
            </button>
          )}
          {can("channel.write") && (
            <button className="btn" onClick={() => nav(`/canais/${id}/editar`)}>
              Editar
            </button>
          )}
          {can("preset.write") && <SaveAsPreset id={id} />}
          {!running && can("channel.write") && (
            <button className="btn ghost" onClick={() => setDeleteOpen(true)}>
              Remover
            </button>
          )}
        </div>
      </div>
      <ErrorNotice error={actionErr} />
      {c.restart_required && (
        <div className="notice">
          A configuração gravada é diferente da que está no ar.{" "}
          {can("channel.write") && (
            <button className="btn" onClick={() => setApplyOpen(true)}>
              Aplicar agora
            </button>
          )}
        </div>
      )}

      <div className="detail-grid">
        <section className="section">
          <div className="detail-picture">
            <Thumb id={id} running={running} name={c.name} />
          </div>
          <div className="detail-meters" aria-label="Áudio">
            {(m?.audio_peak_dbfs ?? []).map((p, i) => (
              <Meter key={i} dbfs={p} label={String(i + 1)} />
            ))}
          </div>
        </section>

        <section className="section">
          <h2>Sinal</h2>
          <dl className="facts">
            <dt>Entrada</dt>
            <dd>{m ? (m.input_present ? "Presente" : "Ausente (slate ou congelado)") : "—"}</dd>
            <dt>Formato</dt>
            <dd className="num">{m?.input_format ?? "—"}</dd>
            <dt>Taxa de entrada</dt>
            <dd className="num">{fmtKbps(m?.input_bitrate_kbps)}</dd>
            <dt>Quadros por segundo</dt>
            <dd className="num">{m ? m.fps.toFixed(2) : "—"}</dd>
            <dt>Quadros descartados</dt>
            <dd className="num">{m?.dropped_frames ?? "—"}</dd>
            <dt>Erros de continuidade</dt>
            <dd className="num">{m?.cc_errors ?? "—"}</dd>
            <dt>Closed caption</dt>
            <dd>{m ? (m.captions_present ? "Presente" : "Ausente") : "—"}</dd>
            {m?.input_srt && (
              <>
                <dt>SRT da entrada</dt>
                <dd className="num">
                  RTT {m.input_srt.rtt_ms.toFixed(0)} ms, banda{" "}
                  {fmtKbps(m.input_srt.bandwidth_kbps)}, perda {m.input_srt.loss_pct.toFixed(2)}%,
                  retransmitidos {m.input_srt.retransmitted}, descartados {m.input_srt.dropped}
                  {m.input_peer ? `, de ${m.input_peer}` : ""}
                </dd>
                <dt>Quedas do SRT na última hora</dt>
                <dd className={`num ${(m.input_srt.drops_1h ?? 0) > 5 ? "warn-text" : ""}`}>
                  {drops(m.input_srt.drops_1h)}
                </dd>
              </>
            )}
            <dt>Reinícios automáticos</dt>
            <dd className="num">{live.restarts}</dd>
          </dl>
        </section>

        {m?.auto_captions && <AutoCaptionsPanel a={m.auto_captions} />}

        {scte && can("channel.splice") && <BreakPanel id={id} live={live} onChange={refresh} />}

        <section className="section wide">
          <h2>Saídas</h2>
          <table className="grid">
            <thead>
              <tr>
                <th>Nome</th>
                <th>Tipo</th>
                <th>Destino</th>
                <th>Estado</th>
                <th>Taxa</th>
              </tr>
            </thead>
            <tbody>
              {c.outputs.map((o) => {
                const om = o.id ? m?.outputs[o.id] : undefined;
                return (
                  <tr key={o.id}>
                    <td>{o.name}</td>
                    <td>{o.kind.toUpperCase()}</td>
                    <td className="num">{destination(o)}</td>
                    <td>
                      {o.enabled === false
                        ? "Desligada"
                        : om
                          ? (OUT_STATE[om.state] ?? om.state)
                          : "—"}
                      {om?.srt && (
                        <div className="muted num">
                          RTT {om.srt.rtt_ms.toFixed(0)} ms · banda {fmtKbps(om.srt.bandwidth_kbps)}{" "}
                          · perda {om.srt.loss_pct.toFixed(2)}% · retransmitidos{" "}
                          {om.srt.retransmitted} · descartados {om.srt.dropped} ·{" "}
                          {drops(om.srt.drops_1h)}
                          {om.peer ? ` · ${om.peer}` : ""}
                        </div>
                      )}
                    </td>
                    <td className="num">{om ? fmtKbps(om.bitrate_kbps) : "—"}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>

        {(live.alarms?.length ?? 0) > 0 && (
          <section className="section wide">
            <h2>Condições de alarme agora</h2>
            <ul>
              {live.alarms!.map((a) => (
                <li key={a.code + (a.output_id ?? "")}>
                  <strong>{a.code}</strong> {a.message}{" "}
                  <span className="muted">desde {fmtTime(a.since)}</span>
                </li>
              ))}
            </ul>
          </section>
        )}

        <section className="section wide">
          <h2>Eventos</h2>
          {events.length === 0 ? (
            <p className="muted">Nenhum evento registrado.</p>
          ) : (
            <table className="grid">
              <tbody>
                {events.map((e) => (
                  <tr key={`${e.id}-${e.at}`}>
                    <td className="num">{fmtTime(e.at)}</td>
                    <td>{EVENT_LABEL[e.type] ?? e.type}</td>
                    <td>{describe(e)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </section>
      </div>

      <ConfirmByName
        open={stopOpen}
        onOpenChange={setStopOpen}
        title="Parar o canal"
        name={c.name}
        actionLabel="Parar canal"
        warning={
          <p>
            Este canal está no ar com {outputsOn} {outputsOn === 1 ? "saída" : "saídas"}. Quem
            recebe o sinal vai ficar sem ele até o canal voltar.
          </p>
        }
        onConfirm={async () => {
          await post(`channels/${id}/actions/stop`, { confirm_name: c.name });
          refresh();
        }}
      />
      <Confirm
        open={applyOpen}
        onOpenChange={setApplyOpen}
        title="Aplicar a configuração nova"
        actionLabel="Aplicar e reiniciar"
        danger
        onConfirm={async () => {
          await post(`channels/${id}/actions/apply`);
          refresh();
        }}
      >
        <p>
          O canal reinicia com a configuração gravada: as saídas ficam sem sinal por alguns
          segundos. Se a configuração nova não entrar no ar, a anterior volta sozinha.
        </p>
      </Confirm>
      <Confirm
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        title="Remover o canal"
        actionLabel="Remover canal"
        danger
        onConfirm={async () => {
          await del(`channels/${id}`, c.version);
          void qc.invalidateQueries({ queryKey: ["channels"] });
          nav("/");
        }}
      >
        <p>O canal {c.name} sai da lista. A exclusão definitiva acontece depois de 30 dias.</p>
      </Confirm>
    </>
  );
}

const OUT_STATE: Record<string, string> = {
  connected: "Conectada",
  connecting: "Conectando",
  reconnecting: "Reconectando",
  idle: "Esperando",
  sending: "Enviando",
  disabled: "Desligada",
  error: "Erro",
};

function destination(o: Record<string, unknown>): string {
  if (typeof o.url === "string") return o.url;
  const s = (o[o.kind as string] ?? {}) as Record<string, unknown>;
  if (s.address) return `${s.address}:${s.port}`;
  if (s.port) return `porta ${s.port}`;
  if (s.sdi_port_id) return String(s.sdi_port_id);
  return "—";
}

/** Break comercial (US-6.2): sai com duração e volta automática, ou volta à mão. */
function BreakPanel({ id, live, onChange }: { id: string; live: Live; onChange: () => void }) {
  const [duration, setDuration] = useState(120);
  const [err, setErr] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const b = live.current_break;
  useEffect(() => {
    if (!b) return;
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, [b]);
  const remaining =
    b?.since && b.duration_ms
      ? Math.max(
          0,
          Math.round((Date.parse(b.since) + (b.starts_in_ms ?? 0) + b.duration_ms - now) / 1000),
        )
      : null;
  const send = async (body: object) => {
    setBusy(true);
    setErr(null);
    try {
      await post(`channels/${id}/splices`, body, { idempotencyKey: crypto.randomUUID() });
      onChange();
    } catch (e) {
      setErr(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="section">
      <h2>Break comercial</h2>
      {b ? (
        <>
          <p>
            Em break, evento <span className="num">{b.event_id}</span>
            {remaining !== null && (
              <>
                , volta em <span className="num">{remaining}</span> s
              </>
            )}
            .
          </p>
          <button className="btn primary" disabled={busy} onClick={() => send({ type: "in" })}>
            Voltar ao programa
          </button>
        </>
      ) : (
        <>
          <TextField
            label="Duração (segundos)"
            type="number"
            min={5}
            max={600}
            value={duration}
            onChange={(e) => setDuration(Number(e.target.value))}
            hint="O equipamento a jusante volta sozinho ao fim."
          />
          <button
            className="btn danger"
            disabled={busy || duration < 5}
            onClick={() =>
              send({
                type: "out",
                duration_ms: duration * 1000,
                event_id: Math.floor(Date.now() / 1000) % 4_000_000_000,
              })
            }
          >
            Iniciar break
          </button>
        </>
      )}
      <ErrorNotice error={err} />
    </section>
  );
}

function SaveAsPreset({ id }: { id: string }) {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const [template, setTemplate] = useState(true);
  const nav = useNavigate();
  return (
    <>
      <button className="btn ghost" onClick={() => setOpen(true)}>
        Salvar como preset
      </button>
      <Confirm
        open={open}
        onOpenChange={setOpen}
        title="Salvar como preset"
        actionLabel="Salvar preset"
        onConfirm={async () => {
          await post(`channels/${id}/actions/save-as-preset`, { name, is_template: template });
          nav("/presets");
        }}
      >
        <TextField label="Nome do preset" value={name} onChange={(e) => setName(e.target.value)} />
        <label className="check">
          <input
            type="checkbox"
            checked={template}
            onChange={(e) => setTemplate(e.target.checked)}
          />
          Modelo: sem os destinos das saídas (quem cria o canal informa)
        </label>
        <p className="muted">Senhas e chaves nunca entram em presets.</p>
      </Confirm>
    </>
  );
}

const AUTOCAP_STATE: Record<string, string> = {
  iniciando: "Carregando o modelo",
  ouvindo: "Ouvindo",
  parada: "Parada",
  nao_instalada: "Não instalada",
};

/** Legenda automática (Calíope): estado, atraso, se o processador acompanha e as últimas linhas. */
export function AutoCaptionsPanel({ a }: { a: AutoCaptionStats }) {
  const ok = a.state === "ouvindo";
  const slow = ok && a.rtf > 0.9;
  return (
    <section className="section" aria-label="Legenda automática">
      <h2>Legenda automática</h2>
      <dl className="facts">
        <dt>Estado</dt>
        <dd className={ok ? "" : "warn-text"}>
          {AUTOCAP_STATE[a.state] ?? a.state}
          {a.reason ? ` — ${a.reason}` : ""}
        </dd>
        <dt>Modelo</dt>
        <dd className="num">{a.model || "—"}</dd>
        <dt>Atraso da legenda</dt>
        <dd className="num">{a.latency_ms ? `${(a.latency_ms / 1000).toFixed(1)} s` : "—"}</dd>
        <dt>Carga do reconhecimento</dt>
        <dd className={`num ${slow ? "warn-text" : ""}`}>
          {a.rtf ? `${Math.round(a.rtf * 100)}% do tempo real` : "—"}
          {slow ? " (no limite: use um modelo menor ou a GPU)" : ""}
        </dd>
        <dt>Áudio descartado</dt>
        <dd className={`num ${a.dropped_s > 0 ? "warn-text" : ""}`}>
          {a.dropped_s > 0 ? `${a.dropped_s.toFixed(1)} s para não atrasar` : "Nenhum"}
        </dd>
      </dl>
      {a.lines.length > 0 && (
        <ol className="autocap-lines" aria-label="Últimas linhas">
          {a.lines.map((l, i) => (
            <li key={i}>{l}</li>
          ))}
        </ol>
      )}
    </section>
  );
}
