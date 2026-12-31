/**
 * MPTS (US-5.3 e Lote G): junta vários canais num só transport stream. Cada canal pode
 * ter uma tabela de PIDs (filtro e remapeamento com component tag, como o ISMUX), nome e
 * tipo de serviço e versão da PMT; o MPTS tem TSID, Network ID e versões da PAT e da SDT.
 * A tabela pode vir do backup do mux Hitachi, e a prévia mostra o que vai sair.
 */
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, del, get, patch, post } from "../api/client";
import type { ChannelSummary } from "../api/types";
import { useAuth } from "../auth/context";
import { Confirm, ErrorNotice, Field } from "../components/ui";
import { fmtKbps } from "../components/format";
import {
  applyBackup,
  draftsFrom,
  emptyMember,
  fillRows,
  memberKey,
  ONE_SEG,
  tablesIn,
  toMemberIn,
  TV,
  type Backup,
  type MemberDraft,
  type MuxView,
  type Preview,
  type TablesDraft,
} from "./muxTable";
import "./editor.css";

interface Proposal {
  channel_id: string;
  program?: "main" | "oneseg";
  channel: string;
  service_id: number;
  original_service_id: number;
  pid_offset: number;
}

const MUX_STATE: Record<string, string> = {
  running: "No ar",
  restarting: "Reiniciando",
  stopped: "Parado",
};

/** Prévia pedida ao servidor com uma pausa curta depois da última mudança. */
function usePreview(
  muxId: string | undefined,
  members: MemberDraft[],
  onResult: (p: Preview) => void,
) {
  const [preview, setPreview] = useState<Preview | null>(null);
  const latest = useRef(onResult);
  useEffect(() => {
    latest.current = onResult;
  });
  const enough = members.length >= 2;
  const body = JSON.stringify({ mux_id: muxId, members: members.map(toMemberIn) });
  useEffect(() => {
    if (!enough) return;
    const ctl = new AbortController();
    const t = setTimeout(() => {
      post<Preview>("muxes/preview", JSON.parse(body), { signal: ctl.signal })
        .then((p) => {
          setPreview(p);
          latest.current(p);
        })
        .catch(() => undefined);
    }, 350);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [body, enough]);
  return enough ? preview : null;
}

function MemberCard({
  m,
  index,
  name,
  onChange,
  error,
}: {
  m: MemberDraft;
  index: number;
  name: string;
  onChange: (m: MemberDraft) => void;
  error?: string;
}) {
  const set = (p: Partial<MemberDraft>) => onChange({ ...m, ...p });
  const setRow = (i: number, p: Partial<MemberDraft["rows"][number]>) =>
    set({ rows: m.rows.map((r, k) => (k === i ? { ...r, ...p } : r)) });
  const included = m.rows.filter((r) => r.include).length;
  return (
    <fieldset className="block mux-member">
      <legend>
        {index + 1}. {name}
      </legend>
      <div className="form-grid">
        <Field label="Service ID" hint="Vazio = o do canal.">
          {(id) => (
            <input
              id={id}
              inputMode="numeric"
              value={m.service_id}
              onChange={(e) => set({ service_id: e.target.value })}
            />
          )}
        </Field>
        <Field label="Nome do serviço" hint="Vai na SDT. Vazio = sem SDT para ele.">
          {(id) => (
            <input
              id={id}
              maxLength={64}
              value={m.service_name}
              onChange={(e) => set({ service_name: e.target.value })}
            />
          )}
        </Field>
        <Field label="Tipo de serviço">
          {(id) => (
            <select
              id={id}
              value={m.service_type}
              onChange={(e) => set({ service_type: Number(e.target.value) })}
            >
              <option value={TV}>TV</option>
              <option value={ONE_SEG}>Dados (1SEG)</option>
            </select>
          )}
        </Field>
        <Field label="Versão da PMT" hint="0 a 31. Vazio = a do canal.">
          {(id) => (
            <input
              id={id}
              inputMode="numeric"
              value={m.pmt_version}
              onChange={(e) => set({ pmt_version: e.target.value })}
            />
          )}
        </Field>
      </div>
      <div className="mux-mode" role="radiogroup" aria-label={`PIDs de ${name}`}>
        <label className="check">
          <input
            type="radio"
            name={`mode-${memberKey(m)}`}
            checked={m.mode === "offset"}
            onChange={() => set({ mode: "offset" })}
          />
          Deslocar os PIDs automaticamente
        </label>
        <label className="check">
          <input
            type="radio"
            name={`mode-${memberKey(m)}`}
            checked={m.mode === "table"}
            onChange={() => set({ mode: "table" })}
          />
          Tabela de PIDs (escolher cada PID)
        </label>
      </div>
      {m.mode === "table" && (
        <>
          <p className="muted">
            Só os PIDs marcados saem: entrada é o PID no canal, saída é o PID no MPTS. {included} de
            até 40.
          </p>
          <div className="table-scroll">
            <table className="grid pid-table">
              <thead>
                <tr>
                  <th>Sai</th>
                  <th>Componente</th>
                  <th>Entrada</th>
                  <th>Saída</th>
                  <th>Tag</th>
                </tr>
              </thead>
              <tbody>
                {m.rows.map((r, i) => (
                  <tr key={r.in_pid} className={r.include ? undefined : "off"}>
                    <td>
                      <input
                        type="checkbox"
                        aria-label={`${r.label} sai`}
                        checked={r.include}
                        onChange={(e) => setRow(i, { include: e.target.checked })}
                      />
                    </td>
                    <td>{r.label || "…"}</td>
                    <td className="num">{r.in_pid}</td>
                    <td>
                      <input
                        className="pid-input"
                        inputMode="numeric"
                        aria-label={`PID de saída de ${r.label}`}
                        disabled={!r.include}
                        value={r.out_pid}
                        onChange={(e) => setRow(i, { out_pid: e.target.value })}
                      />
                    </td>
                    <td>
                      <input
                        className="pid-input tag"
                        inputMode="numeric"
                        aria-label={`Component tag de ${r.label}`}
                        placeholder="canal"
                        disabled={!r.include}
                        value={r.tag}
                        onChange={(e) => setRow(i, { tag: e.target.value })}
                      />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
      {error && <p className="error">{error}</p>}
    </fieldset>
  );
}

function PreviewBox({ preview }: { preview: Preview | null }) {
  if (!preview) return null;
  if (!preview.ok)
    return (
      <div className="notice error" role="status">
        <strong>A tabela tem um problema:</strong> {preview.message}
      </div>
    );
  return (
    <section className="block" aria-label="Prévia da tabela">
      <h3>Como vai sair</h3>
      {preview.services?.map((s) => (
        <div key={memberKey(s)} className="mux-preview">
          <p>
            <strong>
              {s.service_name ?? s.channel} · Service ID {s.service_id}
            </strong>{" "}
            <span className="muted">
              {s.service_type === ONE_SEG ? "dados (1SEG)" : "TV"} · PMT {s.pmt_pid ?? "—"} · PCR{" "}
              {s.pcr_pid ?? "sem PCR"}
            </span>
          </p>
          <div className="table-scroll">
            <table className="grid">
              <thead>
                <tr>
                  <th>Componente</th>
                  <th>Entrada</th>
                  <th>Saída</th>
                  <th>Tag</th>
                </tr>
              </thead>
              <tbody>
                {s.streams.map((x) => (
                  <tr key={x.in_pid} className={x.out_pid == null ? "off" : undefined}>
                    <td>{x.label}</td>
                    <td className="num">{x.in_pid}</td>
                    <td className="num">{x.out_pid ?? "não sai"}</td>
                    <td className="num">{x.component_tag ?? "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      ))}
    </section>
  );
}

function MuxForm({ editing, onDone }: { editing?: MuxView; onDone: () => void }) {
  const qc = useQueryClient();
  const channels = useQuery({
    queryKey: ["channels"],
    queryFn: () => get<{ items: ChannelSummary[] }>("channels"),
    enabled: !editing,
  });
  const initial = editing ? draftsFrom(editing) : null;
  const [name, setName] = useState(editing?.name ?? "");
  const [rate, setRate] = useState(editing?.mux_rate_kbps ?? 38000);
  const [address, setAddress] = useState(editing?.output.address ?? "239.10.0.1");
  const [port, setPort] = useState(editing?.output.port ?? 5000);
  const [tables, setTables] = useState<TablesDraft>(
    initial?.tables ?? { tsid: "1", onid: "1", pat_version: "0", sdt_version: "0" },
  );
  const [members, setMembers] = useState<MemberDraft[]>(initial?.members ?? []);
  const [backup, setBackup] = useState<Backup | null>(null);
  const [choice, setChoice] = useState<(number | undefined)[]>([]);
  const [notes, setNotes] = useState<string[]>([]);
  const [proposal, setProposal] = useState<Proposal[] | null>(null);
  const [err, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);
  const file = useRef<HTMLInputElement>(null);
  // as linhas da tabela vêm dos PIDs de cada canal (e das rotas gravadas, na edição)
  const preview = usePreview(editing?.id, members, (p) =>
    setMembers((ms) => fillRows(ms, p.channels)),
  );
  const chInfo = preview?.channels ?? [];

  const apply = (b: Backup, ch: (number | undefined)[]) => {
    const r = applyBackup(b, members, chInfo, ch);
    setMembers(r.members);
    setTables(r.tables);
    setNotes(r.notes);
    setChoice(r.picked);
  };

  const onFile = async (f: File | undefined) => {
    setOther(null);
    if (!f) return;
    try {
      const b = await post<Backup>("muxes/import-backup", { xml: await f.text() });
      setBackup(b);
      if (members.length && chInfo.length) apply(b, []);
    } catch (e) {
      setOther(e);
    } finally {
      if (file.current) file.current.value = "";
    }
  };

  const submit = async (accept: boolean) => {
    setErr(null);
    setOther(null);
    const ms = members.map((m) => {
      const p = proposal?.find((x) => memberKey(x) === memberKey(m));
      const base = toMemberIn(m);
      return p && !base.routes
        ? { ...base, service_id: base.service_id ?? p.service_id, pid_offset: p.pid_offset }
        : base;
    });
    const body = {
      name,
      mux_rate_kbps: rate,
      output: { address, port },
      ...tablesIn(tables),
      members: ms,
      accept_remap: accept,
    };
    try {
      if (editing) await patch(`muxes/${editing.id}`, body, editing.version);
      else await post("muxes", body);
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
  const nameOf = (m: { channel_id: string; program?: "main" | "oneseg" }) => {
    const id = m.channel_id;
    const base =
      eligible.find((c) => c.id === id)?.name ??
      editing?.members.find((x) => x.channel_id === id)?.channel_name ??
      id;
    return (
      chInfo.find((c) => memberKey(c) === memberKey(m))?.name ??
      (m.program === "oneseg" ? `${base} (1seg)` : base)
    );
  };
  const tableField = (k: keyof TablesDraft, label: string, hint?: string) => (
    <Field label={label} hint={hint} error={err?.fieldMessage(k)}>
      {(id, invalid) => (
        <input
          id={id}
          inputMode="numeric"
          aria-invalid={invalid}
          value={tables[k]}
          onChange={(e) => setTables({ ...tables, [k]: e.target.value })}
        />
      )}
    </Field>
  );

  return (
    <div className="block">
      <h2>{editing ? `Editar ${editing.name}` : "Novo MPTS"}</h2>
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
        <Field label="Destino (IP)" error={err?.fieldMessage("output")}>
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
        <legend>Tabelas</legend>
        <div className="form-grid">
          {tableField("tsid", "TSID")}
          {tableField("onid", "Network ID (ONID)", "Vai na SDT.")}
          {tableField("pat_version", "Versão da PAT", "0 a 31.")}
          {tableField("sdt_version", "Versão da SDT", "0 a 31.")}
        </div>
        <div className="row">
          <input
            ref={file}
            type="file"
            accept=".xml,text/xml,application/xml"
            hidden
            aria-label="Arquivo de backup do mux"
            onChange={(e) => void onFile(e.target.files?.[0])}
          />
          <button
            type="button"
            className="btn ghost"
            disabled={members.length === 0}
            onClick={() => file.current?.click()}
          >
            Importar backup do mux
          </button>
          {members.length === 0 && <span className="muted">Escolha os canais primeiro.</span>}
        </div>
        {backup && (
          <div className="notice info" role="status">
            <p>
              Backup lido: {backup.network_name}, Network ID {backup.network_id},{" "}
              {backup.services.length} serviços. Confira o serviço de cada canal:
            </p>
            <div className="form-grid">
              {members.map((m, i) => (
                <Field key={memberKey(m)} label={nameOf(m)}>
                  {(id) => (
                    <select
                      id={id}
                      value={choice[i] ?? -1}
                      onChange={(e) => {
                        const c = [...choice];
                        c[i] = Number(e.target.value);
                        apply(backup, c);
                      }}
                    >
                      <option value={-1}>Nenhum</option>
                      {backup.services.map((s, k) => (
                        <option key={s.service_id} value={k}>
                          {s.name} ({s.service_id})
                        </option>
                      ))}
                    </select>
                  )}
                </Field>
              ))}
            </div>
            {notes.length > 0 && (
              <ul className="mux-notes">
                {notes.map((n) => (
                  <li key={n}>{n}</li>
                ))}
              </ul>
            )}
          </div>
        )}
      </fieldset>

      {!editing && (
        <fieldset className="block">
          <legend>Canais</legend>
          {eligible.length === 0 && (
            <p className="muted">Nenhum encoder ou transcoder cadastrado.</p>
          )}
          {eligible.flatMap((c) =>
            (c.oneseg ? (["main", "oneseg"] as const) : (["main"] as const)).map((prog) => {
              const key = memberKey({ channel_id: c.id, program: prog });
              return (
                <label key={key} className="check">
                  <input
                    type="checkbox"
                    checked={members.some((m) => memberKey(m) === key)}
                    onChange={(e) => {
                      setProposal(null);
                      setMembers(
                        e.target.checked
                          ? [...members, emptyMember(c.id, prog)]
                          : members.filter((m) => memberKey(m) !== key),
                      );
                    }}
                  />
                  {prog === "oneseg" ? `${c.name} — 1seg (PIP)` : c.name}
                </label>
              );
            }),
          )}
        </fieldset>
      )}

      {members.map((m, i) => (
        <MemberCard
          key={memberKey(m)}
          m={m}
          index={i}
          name={nameOf(m)}
          onChange={(nm) => {
            setProposal(null);
            setMembers(members.map((x, k) => (k === i ? nm : x)));
          }}
          error={err?.fieldMessage(`members[${i}].service_name`)}
        />
      ))}
      {err?.fieldMessage("members") && <p className="error">{err.fieldMessage("members")}</p>}

      <PreviewBox preview={preview} />

      {proposal && (
        <div className="notice info">
          <p>Os canais usam os mesmos PIDs ou Service IDs. O servidor propõe:</p>
          <div className="table-scroll">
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
                  <tr key={memberKey(p)}>
                    <td>{p.channel}</td>
                    <td className="num">
                      {p.original_service_id === p.service_id
                        ? p.service_id
                        : `${p.original_service_id} → ${p.service_id}`}
                    </td>
                    <td className="num">
                      {p.pid_offset === 0 ? "sem mudança" : `+${p.pid_offset}`}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <p className="muted">
            Os receptores que sintonizam pelo Service ID precisam ser atualizados.
          </p>
        </div>
      )}
      <ErrorNotice error={other} />
      {editing?.desired_state === "running" && (
        <p className="muted">O MPTS está no ar: ao salvar, ele reinicia com a tabela nova.</p>
      )}
      <div className="row">
        <button className="btn ghost" onClick={onDone}>
          Cancelar
        </button>
        {proposal ? (
          <button className="btn primary" onClick={() => void submit(true)}>
            Aceitar remapeamento e {editing ? "salvar" : "criar"}
          </button>
        ) : (
          <button
            className="btn primary"
            disabled={members.length < 2}
            onClick={() => void submit(false)}
          >
            {editing ? "Salvar tabelas" : "Criar MPTS"}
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
    queryFn: () => get<{ items: MuxView[] }>("muxes"),
    refetchInterval: 5_000,
  });
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<MuxView | null>(null);
  const [removing, setRemoving] = useState<MuxView | null>(null);
  const [stopping, setStopping] = useState<MuxView | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const canWrite = can("preset.write");
  const act = async (m: MuxView, a: "start" | "stop") => {
    setErr(null);
    try {
      await post(`muxes/${m.id}/actions/${a}`);
      await qc.invalidateQueries({ queryKey: ["muxes"] });
    } catch (e) {
      setErr(e);
    }
  };
  const items = q.data?.items ?? [];
  const busy = creating || editing !== null;
  return (
    <>
      <div className="page-head">
        <div>
          <h1>MPTS</h1>
          <p className="muted">
            Vários canais num só transport stream, para o transmissor ou o satélite.
          </p>
        </div>
        {canWrite && !busy && (
          <button className="btn primary" onClick={() => setCreating(true)}>
            Novo MPTS
          </button>
        )}
      </div>
      {creating && <MuxForm onDone={() => setCreating(false)} />}
      {editing && <MuxForm key={editing.id} editing={editing} onDone={() => setEditing(null)} />}
      <ErrorNotice error={err} />
      {q.isSuccess && items.length === 0 && !creating && (
        <p className="muted">Nenhum MPTS configurado.</p>
      )}
      {!editing &&
        items.map((m) => {
          const stats = new Map(m.status.stats?.members?.map((s) => [s.channel_id, s]));
          return (
            <section key={m.id} className="block">
              <div className="page-head">
                <div>
                  <h2>{m.name}</h2>
                  <p className="muted">
                    {MUX_STATE[m.status.state]} · {m.output.address}:{m.output.port} · TSID {m.tsid}{" "}
                    · ONID {m.onid} · PAT v{m.pat_version ?? 0} ·{" "}
                    {m.status.stats?.out_kbps !== undefined
                      ? `${fmtKbps(m.status.stats.out_kbps)} de ${fmtKbps(m.mux_rate_kbps)}`
                      : fmtKbps(m.mux_rate_kbps)}
                  </p>
                  {m.status.last_error && (
                    <p className="error">Último erro: {m.status.last_error}</p>
                  )}
                </div>
                <div className="row">
                  {can("channel.start_stop") &&
                    (m.status.state === "stopped" ? (
                      <button className="btn primary" onClick={() => void act(m, "start")}>
                        Iniciar
                      </button>
                    ) : (
                      <button className="btn danger" onClick={() => setStopping(m)}>
                        Parar
                      </button>
                    ))}
                  {canWrite && !busy && (
                    <button className="btn ghost" onClick={() => setEditing(m)}>
                      Editar tabelas
                    </button>
                  )}
                  {canWrite && (
                    <button className="btn ghost" onClick={() => setRemoving(m)}>
                      Remover
                    </button>
                  )}
                </div>
              </div>
              <div className="table-scroll">
                <table className="grid">
                  <thead>
                    <tr>
                      <th>Canal</th>
                      <th>Serviço</th>
                      <th>Service ID</th>
                      <th>PIDs</th>
                      <th>Recebendo</th>
                    </tr>
                  </thead>
                  <tbody>
                    {m.members.map((mb) => {
                      const s = stats.get(memberKey(mb));
                      return (
                        <tr key={memberKey(mb)}>
                          <td>
                            <Link to={`/canais/${mb.channel_id}`}>
                              {mb.channel_name ?? mb.channel_id}
                              {mb.program === "oneseg" ? " (1seg)" : ""}
                            </Link>
                          </td>
                          <td>{mb.service_name ?? <span className="muted">—</span>}</td>
                          <td className="num">{mb.service_id}</td>
                          <td className="num">
                            {mb.routes
                              ? `tabela (${mb.routes.length})`
                              : mb.pid_offset === 0
                                ? "sem mudança"
                                : `+${mb.pid_offset}`}
                          </td>
                          <td>
                            {!s ? (
                              <span className="muted">—</span>
                            ) : s.receiving ? (
                              fmtKbps(s.in_kbps ?? 0)
                            ) : (
                              <strong>Sem sinal do canal</strong>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </section>
          );
        })}
      {stopping && (
        <Confirm
          open
          onOpenChange={(v) => !v && setStopping(null)}
          title={`Parar ${stopping.name}?`}
          actionLabel="Parar MPTS"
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
