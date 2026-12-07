/**
 * MPTS (US-5.3): junta vários canais num só transport stream. O servidor propõe o
 * remapeamento quando PIDs ou Service IDs se repetem; a pessoa confere e aceita.
 */
import { useState } from "react";
import { Link } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, del, get, post } from "../api/client";
import type { ChannelSummary } from "../api/types";
import { useAuth } from "../auth/context";
import { Confirm, ErrorNotice, Field } from "../components/ui";
import { fmtKbps } from "../components/format";
import "./editor.css";

interface Mux {
  id: string;
  name: string;
  tsid: number;
  mux_rate_kbps: number;
  output: { address: string; port: number; interface?: string };
  desired_state: "running" | "stopped";
  members: {
    channel_id: string;
    channel_name: string | null;
    service_id: number;
    pid_offset: number;
  }[];
  status: {
    state: "running" | "restarting" | "stopped";
    restarts: number;
    last_error?: string;
    stats?: {
      out_kbps: number;
      members: { channel_id: string; in_kbps: number; receiving: boolean }[];
    };
  };
  version: number;
}

interface Proposal {
  channel_id: string;
  channel: string;
  service_id: number;
  original_service_id: number;
  pid_offset: number;
}

const MUX_STATE: Record<Mux["status"]["state"], string> = {
  running: "No ar",
  restarting: "Reiniciando",
  stopped: "Parado",
};

function NewMux({ onDone }: { onDone: () => void }) {
  const qc = useQueryClient();
  const channels = useQuery({
    queryKey: ["channels"],
    queryFn: () => get<{ items: ChannelSummary[] }>("channels"),
  });
  const [name, setName] = useState("");
  const [rate, setRate] = useState(38000);
  const [address, setAddress] = useState("239.10.0.1");
  const [port, setPort] = useState(5000);
  const [picked, setPicked] = useState<string[]>([]);
  const [proposal, setProposal] = useState<Proposal[] | null>(null);
  const [err, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);

  const submit = async (accept: boolean) => {
    setErr(null);
    setOther(null);
    try {
      await post("muxes", {
        name,
        mux_rate_kbps: rate,
        output: { address, port },
        members: picked.map((channel_id) => {
          const p = proposal?.find((x) => x.channel_id === channel_id);
          return p
            ? { channel_id, service_id: p.service_id, pid_offset: p.pid_offset }
            : { channel_id };
        }),
        accept_remap: accept,
      });
      await qc.invalidateQueries({ queryKey: ["muxes"] });
      onDone();
    } catch (e) {
      if (e instanceof ApiError && e.code === "MPTS_REMAP_REQUIRED")
        setProposal(e.body.proposal as Proposal[]);
      else if (e instanceof ApiError && e.errors.length) setErr(e);
      else setOther(e);
    }
  };

  const eligible = (channels.data?.items ?? []).filter((c) => c.type !== "decoder");
  return (
    <div className="block">
      <div className="form-grid">
        <Field label="Nome" error={err?.fieldMessage("name")}>
          {(id, invalid) => (
            <input
              id={id}
              aria-invalid={invalid}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          )}
        </Field>
        <Field
          label="Taxa total (kbit/s)"
          hint="Precisa caber a soma dos canais, com folga."
          error={err?.fieldMessage("mux_rate_kbps")}
        >
          {(id, invalid) => (
            <input
              id={id}
              type="number"
              aria-invalid={invalid}
              value={rate}
              onChange={(e) => setRate(Number(e.target.value))}
            />
          )}
        </Field>
        <Field label="Destino (IP)" error={err?.fieldMessage("output.address")}>
          {(id, invalid) => (
            <input
              id={id}
              aria-invalid={invalid}
              value={address}
              onChange={(e) => setAddress(e.target.value)}
            />
          )}
        </Field>
        <Field label="Porta" error={err?.fieldMessage("output.port")}>
          {(id, invalid) => (
            <input
              id={id}
              type="number"
              aria-invalid={invalid}
              value={port}
              onChange={(e) => setPort(Number(e.target.value))}
            />
          )}
        </Field>
      </div>
      <fieldset className="block">
        <legend>Canais</legend>
        {eligible.length === 0 && <p className="muted">Nenhum encoder ou transcoder cadastrado.</p>}
        {eligible.map((c) => (
          <label key={c.id} className="check">
            <input
              type="checkbox"
              checked={picked.includes(c.id)}
              onChange={(e) => {
                setProposal(null);
                setPicked(e.target.checked ? [...picked, c.id] : picked.filter((x) => x !== c.id));
              }}
            />
            {c.name}
          </label>
        ))}
        {err?.fieldMessage("members") && <p className="error">{err.fieldMessage("members")}</p>}
      </fieldset>
      {proposal && (
        <div className="notice info">
          <p>Os canais usam os mesmos PIDs ou Service IDs. O servidor propõe:</p>
          <table className="grid">
            <thead>
              <tr>
                <th>Canal</th>
                <th>Service ID</th>
                <th>PIDs</th>
              </tr>
            </thead>
            <tbody>
              {proposal.map((p) => (
                <tr key={p.channel_id}>
                  <td>{p.channel}</td>
                  <td className="num">
                    {p.original_service_id === p.service_id
                      ? p.service_id
                      : `${p.original_service_id} → ${p.service_id}`}
                  </td>
                  <td className="num">{p.pid_offset === 0 ? "sem mudança" : `+${p.pid_offset}`}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <p className="muted">
            Os receptores que sintonizam pelo Service ID precisam ser atualizados.
          </p>
        </div>
      )}
      <ErrorNotice error={other} />
      <div className="row">
        <button className="btn ghost" onClick={onDone}>
          Cancelar
        </button>
        {proposal ? (
          <button className="btn primary" onClick={() => void submit(true)}>
            Aceitar remapeamento e criar
          </button>
        ) : (
          <button
            className="btn primary"
            disabled={picked.length < 1}
            onClick={() => void submit(false)}
          >
            Criar MPTS
          </button>
        )}
      </div>
    </div>
  );
}

export default function Mpts() {
  const { can } = useAuth();
  const qc = useQueryClient();
  const q = useQuery({
    queryKey: ["muxes"],
    queryFn: () => get<{ items: Mux[] }>("muxes"),
    refetchInterval: 5_000,
  });
  const [creating, setCreating] = useState(false);
  const [removing, setRemoving] = useState<Mux | null>(null);
  const [stopping, setStopping] = useState<Mux | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const canWrite = can("preset.write");
  const act = async (m: Mux, a: "start" | "stop") => {
    setErr(null);
    try {
      await post(`muxes/${m.id}/actions/${a}`);
      await qc.invalidateQueries({ queryKey: ["muxes"] });
    } catch (e) {
      setErr(e);
    }
  };
  const items = q.data?.items ?? [];
  return (
    <>
      <div className="page-head">
        <div>
          <h1>MPTS</h1>
          <p className="muted">
            Vários canais num só transport stream, para o transmissor ou o satélite.
          </p>
        </div>
        {canWrite && !creating && (
          <button className="btn primary" onClick={() => setCreating(true)}>
            Novo MPTS
          </button>
        )}
      </div>
      {creating && <NewMux onDone={() => setCreating(false)} />}
      <ErrorNotice error={err} />
      {q.isSuccess && items.length === 0 && !creating && (
        <p className="muted">Nenhum MPTS configurado.</p>
      )}
      {items.map((m) => {
        const stats = new Map(m.status.stats?.members.map((s) => [s.channel_id, s]));
        return (
          <section key={m.id} className="block">
            <div className="page-head">
              <div>
                <h2>{m.name}</h2>
                <p className="muted">
                  {MUX_STATE[m.status.state]} · {m.output.address}:{m.output.port} · TSID {m.tsid} ·{" "}
                  {m.status.stats
                    ? `${fmtKbps(m.status.stats.out_kbps)} de ${fmtKbps(m.mux_rate_kbps)}`
                    : fmtKbps(m.mux_rate_kbps)}
                </p>
                {m.status.last_error && <p className="error">Último erro: {m.status.last_error}</p>}
              </div>
              {can("channel.start_stop") && (
                <div className="row">
                  {m.status.state === "stopped" ? (
                    <button className="btn primary" onClick={() => void act(m, "start")}>
                      Pôr no ar
                    </button>
                  ) : (
                    <button className="btn danger" onClick={() => setStopping(m)}>
                      Tirar do ar
                    </button>
                  )}
                  {canWrite && (
                    <button className="btn ghost" onClick={() => setRemoving(m)}>
                      Remover
                    </button>
                  )}
                </div>
              )}
            </div>
            <table className="grid">
              <thead>
                <tr>
                  <th>Canal</th>
                  <th>Service ID</th>
                  <th>Deslocamento de PID</th>
                  <th>Recebendo</th>
                </tr>
              </thead>
              <tbody>
                {m.members.map((mb) => {
                  const s = stats.get(mb.channel_id);
                  return (
                    <tr key={mb.channel_id}>
                      <td>
                        <Link to={`/canais/${mb.channel_id}`}>
                          {mb.channel_name ?? mb.channel_id}
                        </Link>
                      </td>
                      <td className="num">{mb.service_id}</td>
                      <td className="num">{mb.pid_offset}</td>
                      <td>
                        {!s ? (
                          <span className="muted">—</span>
                        ) : s.receiving ? (
                          fmtKbps(s.in_kbps)
                        ) : (
                          <strong>Sem sinal do canal</strong>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </section>
        );
      })}
      {stopping && (
        <Confirm
          open
          onOpenChange={(v) => !v && setStopping(null)}
          title={`Tirar ${stopping.name} do ar?`}
          actionLabel="Tirar do ar"
          danger
          onConfirm={async () => {
            await act(stopping, "stop");
            setStopping(null);
          }}
        >
          Todos os {stopping.members.length} serviços deste MPTS deixam de sair. Os canais continuam
          no ar nas outras saídas.
        </Confirm>
      )}
      {removing && (
        <Confirm
          open
          onOpenChange={(v) => !v && setRemoving(null)}
          title={`Remover ${removing.name}?`}
          actionLabel="Remover MPTS"
          danger
          onConfirm={async () => {
            await del(`muxes/${removing.id}`, removing.version);
            await qc.invalidateQueries({ queryKey: ["muxes"] });
            setRemoving(null);
          }}
        >
          O MPTS sai do ar e as saídas internas dos canais são removidas.
        </Confirm>
      )}
    </>
  );
}
