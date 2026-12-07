/**
 * Alarmes (US-10.1 a US-10.4): abertos com reconhecimento, histórico com filtros,
 * regras (severidade, limite, persistência) e destinos de notificação.
 */
import { useState } from "react";
import { Link } from "react-router";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import * as Tabs from "@radix-ui/react-tabs";
import { ApiError, api, del, get, patch, post } from "../api/client";
import { SEVERITY_LABEL, type Alarm, type AlarmDefinition, type Severity } from "../api/types";
import { useAuth } from "../auth/context";
import { Confirm, ErrorNotice, Field, SeverityTag } from "../components/ui";
import { fmtDuration, fmtTime } from "../components/format";
import "./editor.css";

const SEVERITIES = Object.keys(SEVERITY_LABEL) as Severity[];

/** Segundos desde a abertura (alarme aberto vem sem duração). */
function openFor(iso: string): number {
  return Math.max(0, (Date.now() - new Date(iso).getTime()) / 1000);
}

function AlarmRow({ a, canAck, history }: { a: Alarm; canAck: boolean; history?: boolean }) {
  const qc = useQueryClient();
  const [err, setErr] = useState<unknown>(null);
  const ack = async () => {
    try {
      await post(`alarms/${a.id}/actions/ack`);
      await qc.invalidateQueries({ queryKey: ["alarms"] });
    } catch (e) {
      setErr(e);
    }
  };
  return (
    <tr>
      <td>
        <SeverityTag severity={a.severity} />
      </td>
      <td>
        <strong>{a.code}</strong>
        <div className="muted">{a.message}</div>
        <ErrorNotice error={err} />
      </td>
      <td>
        {a.channel_id ? (
          <Link to={`/canais/${a.channel_id}`}>{a.channel_name ?? a.channel_id}</Link>
        ) : (
          "Servidor"
        )}
      </td>
      <td className="num">{fmtTime(a.opened_at)}</td>
      <td className="num">
        {history
          ? a.cleared_at
            ? fmtDuration(a.duration_s)
            : "Aberto"
          : fmtDuration(a.duration_s ?? openFor(a.opened_at))}
      </td>
      <td>
        {a.acked_by ? (
          <span className="muted">
            Visto por {a.acked_by} às {fmtTime(a.acked_at)}
          </span>
        ) : canAck && !a.cleared_at ? (
          <button className="btn" onClick={() => void ack()}>
            Marcar como visto
          </button>
        ) : (
          <span className="muted">Não visto</span>
        )}
      </td>
    </tr>
  );
}

function AlarmTable({
  items,
  canAck,
  history,
}: {
  items: Alarm[];
  canAck: boolean;
  history?: boolean;
}) {
  return (
    <table className="grid">
      <thead>
        <tr>
          <th>Severidade</th>
          <th>Alarme</th>
          <th>Origem</th>
          <th>Abriu em</th>
          <th>{history ? "Duração" : "Há"}</th>
          <th>Reconhecimento</th>
        </tr>
      </thead>
      <tbody>
        {items.map((a) => (
          <AlarmRow key={a.id} a={a} canAck={canAck} history={history} />
        ))}
      </tbody>
    </table>
  );
}

function Active() {
  const { can } = useAuth();
  const q = useQuery({
    queryKey: ["alarms", "active"],
    queryFn: () => get<{ items: Alarm[]; unacknowledged: number }>("alarms/active"),
    refetchInterval: 10_000,
  });
  const items = q.data?.items ?? [];
  if (q.isSuccess && items.length === 0)
    return <div className="notice info">Nenhum alarme aberto. Tudo em ordem.</div>;
  return (
    <>
      {q.data && q.data.unacknowledged > 0 && (
        <p className="muted">
          {q.data.unacknowledged}{" "}
          {q.data.unacknowledged === 1
            ? "alarme ainda não foi visto"
            : "alarmes ainda não foram vistos"}
          .
        </p>
      )}
      <AlarmTable items={items} canAck={can("alarm.ack")} />
    </>
  );
}

function History() {
  const [severity, setSeverity] = useState("");
  const [code, setCode] = useState("");
  const [from, setFrom] = useState("");
  const q = useInfiniteQuery({
    queryKey: ["alarms", "history", severity, code, from],
    initialPageParam: "",
    queryFn: ({ pageParam }) => {
      const p = new URLSearchParams({ limit: "100" });
      if (severity) p.set("severity", severity);
      if (code) p.set("code", code.trim().toUpperCase());
      if (from) p.set("from", new Date(from).toISOString());
      if (pageParam) p.set("cursor", pageParam);
      return get<{ items: Alarm[]; next_cursor: string | null }>(`alarms/history?${p}`);
    },
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  });
  const items = q.data?.pages.flatMap((p) => p.items) ?? [];
  return (
    <>
      <div className="form-grid filters">
        <Field label="Severidade">
          {(id) => (
            <select id={id} value={severity} onChange={(e) => setSeverity(e.target.value)}>
              <option value="">Todas</option>
              {SEVERITIES.map((s) => (
                <option key={s} value={s}>
                  {SEVERITY_LABEL[s]}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label="Código">
          {(id) => (
            <input
              id={id}
              value={code}
              onChange={(e) => setCode(e.target.value)}
              placeholder="SEM_ENTRADA"
            />
          )}
        </Field>
        <Field label="Desde">
          {(id) => (
            <input
              id={id}
              type="datetime-local"
              value={from}
              onChange={(e) => setFrom(e.target.value)}
            />
          )}
        </Field>
      </div>
      <ErrorNotice error={q.error} />
      {q.isSuccess && items.length === 0 ? (
        <p className="muted">Nenhum alarme no período.</p>
      ) : (
        <AlarmTable items={items} canAck={false} history />
      )}
      {q.hasNextPage && (
        <button
          className="btn"
          disabled={q.isFetchingNextPage}
          onClick={() => void q.fetchNextPage()}
        >
          Carregar mais
        </button>
      )}
    </>
  );
}

function DefinitionRow({ d, canEdit }: { d: AlarmDefinition; canEdit: boolean }) {
  const qc = useQueryClient();
  const [draft, setDraft] = useState<AlarmDefinition | null>(null);
  const [err, setErr] = useState<ApiError | null>(null);
  const cur = draft ?? d;
  const save = async () => {
    try {
      setErr(null);
      await api("PATCH", `alarm-definitions/${d.code}`, {
        body: {
          severity: cur.severity,
          threshold: cur.threshold,
          persistence_ms: cur.persistence_ms,
          clear_persistence_ms: cur.clear_persistence_ms,
          enabled: cur.enabled,
        },
      });
      setDraft(null);
      await qc.invalidateQueries({ queryKey: ["alarm-definitions"] });
    } catch (e) {
      setErr(e as ApiError);
    }
  };
  const num = (k: keyof AlarmDefinition, label: string, scale = 1) => (
    <input
      aria-label={`${label} de ${d.code}`}
      type="number"
      disabled={!canEdit}
      value={cur[k] === null || cur[k] === undefined ? "" : Number(cur[k]) / scale}
      onChange={(e) =>
        setDraft({ ...cur, [k]: e.target.value === "" ? null : Number(e.target.value) * scale })
      }
    />
  );
  return (
    <tr>
      <td>
        <strong>{d.code}</strong>
        <div className="muted">{d.description}</div>
        {err && <div className="error">{err.errors[0]?.message ?? err.message}</div>}
      </td>
      <td>
        <select
          aria-label={`Severidade de ${d.code}`}
          disabled={!canEdit}
          value={cur.severity}
          onChange={(e) => setDraft({ ...cur, severity: e.target.value as Severity })}
        >
          {SEVERITIES.map((s) => (
            <option key={s} value={s}>
              {SEVERITY_LABEL[s]}
            </option>
          ))}
        </select>
      </td>
      <td>
        {d.threshold === null && cur.threshold === null ? (
          <span className="muted">—</span>
        ) : (
          num("threshold", "Limite")
        )}
      </td>
      <td>{num("persistence_ms", "Persistência (s)", 1000)}</td>
      <td>{num("clear_persistence_ms", "Fechamento (s)", 1000)}</td>
      <td>
        <input
          type="checkbox"
          aria-label={`${d.code} ativo`}
          disabled={!canEdit}
          checked={cur.enabled}
          onChange={(e) => setDraft({ ...cur, enabled: e.target.checked })}
        />
      </td>
      <td>
        {draft && (
          <button className="btn primary" onClick={() => void save()}>
            Salvar
          </button>
        )}
      </td>
    </tr>
  );
}

function Definitions() {
  const { can } = useAuth();
  const q = useQuery({
    queryKey: ["alarm-definitions"],
    queryFn: () => get<{ items: AlarmDefinition[] }>("alarm-definitions"),
  });
  return (
    <>
      <p className="muted">
        Persistência: quanto tempo a condição precisa durar para abrir o alarme. Fechamento: quanto
        tempo normal antes de fechar (evita alarme piscando).
      </p>
      <table className="grid">
        <thead>
          <tr>
            <th>Alarme</th>
            <th>Severidade</th>
            <th>Limite</th>
            <th>Persistência (s)</th>
            <th>Fechamento (s)</th>
            <th>Ativo</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {(q.data?.items ?? []).map((d) => (
            <DefinitionRow key={d.code} d={d} canEdit={can("alarm.configure")} />
          ))}
        </tbody>
      </table>
    </>
  );
}

interface Target {
  id: string;
  kind: "webhook" | "snmp_v2c" | "snmp_v3";
  name: string;
  config: Record<string, string | number | undefined>;
  secret: { set: boolean; last4: string | null };
  min_severity: Severity;
  enabled: boolean;
  version: number;
  last_delivery?: { ok: boolean; at: string | null; error: string | null } | null;
}

const KIND_LABEL: Record<Target["kind"], string> = {
  webhook: "Webhook",
  snmp_v2c: "Trap SNMP v2c",
  snmp_v3: "Trap SNMP v3",
};

export function TargetForm({ initial, onDone }: { initial?: Target; onDone: () => void }) {
  const qc = useQueryClient();
  const [kind, setKind] = useState<Target["kind"]>(initial?.kind ?? "webhook");
  const [name, setName] = useState(initial?.name ?? "");
  const [cfg, setCfg] = useState<Record<string, string>>(
    Object.fromEntries(Object.entries(initial?.config ?? {}).map(([k, v]) => [k, String(v ?? "")])),
  );
  const [secret, setSecret] = useState("");
  const [priv, setPriv] = useState("");
  const [minSev, setMinSev] = useState<Severity>(initial?.min_severity ?? "major");
  const [err, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);
  const c = (k: string, label: string, hint?: string, type = "text") => (
    <Field label={label} hint={hint} error={err?.fieldMessage(`config.${k}`)}>
      {(id, invalid, d) => (
        <input
          id={id}
          type={type}
          aria-invalid={invalid}
          aria-describedby={d}
          value={cfg[k] ?? ""}
          onChange={(e) => setCfg({ ...cfg, [k]: e.target.value })}
        />
      )}
    </Field>
  );
  const submit = async () => {
    const config: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(cfg))
      if (v !== "") config[k] = k === "port" ? Number(v) : v;
    const body: Record<string, unknown> = { kind, name, config, min_severity: minSev };
    if (kind === "snmp_v3" ? secret || priv : secret)
      body.secret = kind === "snmp_v3" ? { auth: secret, priv } : secret;
    try {
      setErr(null);
      setOther(null);
      if (initial) {
        delete body.kind;
        await patch(`notification-targets/${initial.id}`, body, initial.version);
      } else await post("notification-targets", body);
      await qc.invalidateQueries({ queryKey: ["notification-targets"] });
      onDone();
    } catch (e) {
      if (e instanceof ApiError && e.errors.length) setErr(e);
      else setOther(e);
    }
  };
  const stored = initial?.secret.set
    ? `Gravado (termina em ${initial.secret.last4}). Digite para trocar.`
    : undefined;
  return (
    <div className="block">
      <div className="form-grid">
        <Field label="Tipo">
          {(id) => (
            <select
              id={id}
              value={kind}
              disabled={Boolean(initial)}
              onChange={(e) => setKind(e.target.value as Target["kind"])}
            >
              {Object.entries(KIND_LABEL).map(([k, l]) => (
                <option key={k} value={k}>
                  {l}
                </option>
              ))}
            </select>
          )}
        </Field>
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
        <Field label="Avisar a partir de">
          {(id) => (
            <select id={id} value={minSev} onChange={(e) => setMinSev(e.target.value as Severity)}>
              {SEVERITIES.map((s) => (
                <option key={s} value={s}>
                  {SEVERITY_LABEL[s]}
                </option>
              ))}
            </select>
          )}
        </Field>
        {kind === "webhook" ? (
          <>
            {c(
              "url",
              "URL",
              "HTTPS de preferência. Endereços internos do servidor são bloqueados.",
            )}
            <Field
              label="Segredo da assinatura (opcional)"
              hint={
                stored ??
                "Mínimo 16 caracteres; assina com HMAC-SHA256 no cabeçalho X-Morfeu-Signature."
              }
              error={err?.fieldMessage("secret")}
            >
              {(id, invalid) => (
                <input
                  id={id}
                  type="password"
                  autoComplete="new-password"
                  aria-invalid={invalid}
                  value={secret}
                  onChange={(e) => setSecret(e.target.value)}
                />
              )}
            </Field>
          </>
        ) : (
          <>
            {c("host", "Receptor (IP ou nome)")}
            {c("port", "Porta", "Padrão 162.", "number")}
            {kind === "snmp_v2c" ? (
              <Field label="Community" hint={stored} error={err?.fieldMessage("secret")}>
                {(id, invalid) => (
                  <input
                    id={id}
                    type="password"
                    autoComplete="new-password"
                    aria-invalid={invalid}
                    value={secret}
                    onChange={(e) => setSecret(e.target.value)}
                  />
                )}
              </Field>
            ) : (
              <>
                {c("user", "Usuário SNMPv3")}
                {c("auth_protocol", "Autenticação", "SHA, SHA-256 ou SHA-512.")}
                {c("priv_protocol", "Privacidade", "AES ou AES-256.")}
                <Field
                  label="Senha de autenticação"
                  hint={stored}
                  error={err?.fieldMessage("secret")}
                >
                  {(id, invalid) => (
                    <input
                      id={id}
                      type="password"
                      autoComplete="new-password"
                      aria-invalid={invalid}
                      value={secret}
                      onChange={(e) => setSecret(e.target.value)}
                    />
                  )}
                </Field>
                <Field label="Senha de privacidade">
                  {(id) => (
                    <input
                      id={id}
                      type="password"
                      autoComplete="new-password"
                      value={priv}
                      onChange={(e) => setPriv(e.target.value)}
                    />
                  )}
                </Field>
              </>
            )}
          </>
        )}
      </div>
      <ErrorNotice error={other} />
      <div className="row">
        <button className="btn ghost" onClick={onDone}>
          Cancelar
        </button>
        <button className="btn primary" onClick={() => void submit()}>
          {initial ? "Salvar destino" : "Criar destino"}
        </button>
      </div>
    </div>
  );
}

function Targets() {
  const { can } = useAuth();
  const qc = useQueryClient();
  const canEdit = can("notification.configure");
  const q = useQuery({
    queryKey: ["notification-targets"],
    queryFn: () => get<{ items: Target[] }>("notification-targets"),
    enabled: canEdit,
  });
  const [editing, setEditing] = useState<Target | "new" | null>(null);
  const [removing, setRemoving] = useState<Target | null>(null);
  const [result, setResult] = useState<Record<string, string>>({});
  if (!canEdit) return <p className="muted">Seu perfil não configura notificações.</p>;
  const test = async (t: Target) => {
    setResult((r) => ({ ...r, [t.id]: "Enviando…" }));
    try {
      const r = await post<{ ok: boolean; detail?: string; error?: string }>(
        `notification-targets/${t.id}/actions/test`,
      );
      setResult((x) => ({
        ...x,
        [t.id]: r.ok ? `Entregue. ${r.detail ?? ""}` : `Falhou: ${r.error}`,
      }));
    } catch (e) {
      setResult((x) => ({ ...x, [t.id]: `Falhou: ${(e as Error).message}` }));
    }
  };
  return (
    <>
      {editing ? (
        <TargetForm
          initial={editing === "new" ? undefined : editing}
          onDone={() => setEditing(null)}
        />
      ) : (
        <button className="btn primary" onClick={() => setEditing("new")}>
          Novo destino
        </button>
      )}
      {q.isSuccess && q.data.items.length === 0 && (
        <p className="muted">
          Nenhum destino. Os alarmes aparecem só no painel até você cadastrar um webhook ou trap
          SNMP.
        </p>
      )}
      <table className="grid">
        <tbody>
          {(q.data?.items ?? []).map((t) => (
            <tr key={t.id}>
              <td>
                <strong>{t.name}</strong>
                <div className="muted">
                  {KIND_LABEL[t.kind]}:{" "}
                  {String(t.config.url ?? `${t.config.host}:${t.config.port ?? 162}`)}
                </div>
              </td>
              <td>A partir de {SEVERITY_LABEL[t.min_severity]}</td>
              <td>
                {result[t.id] ??
                  (t.last_delivery ? (
                    t.last_delivery.ok ? (
                      `Última entrega ${fmtTime(t.last_delivery.at)}`
                    ) : (
                      `Última falhou: ${t.last_delivery.error}`
                    )
                  ) : (
                    <span className="muted">Nada enviado</span>
                  ))}
              </td>
              <td className="row">
                <button className="btn" onClick={() => void test(t)}>
                  Enviar teste
                </button>
                <button className="btn ghost" onClick={() => setEditing(t)}>
                  Editar
                </button>
                <button className="btn ghost" onClick={() => setRemoving(t)}>
                  Remover
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {removing && (
        <Confirm
          open
          onOpenChange={(v) => !v && setRemoving(null)}
          title={`Remover ${removing.name}?`}
          actionLabel="Remover destino"
          danger
          onConfirm={async () => {
            await del(`notification-targets/${removing.id}`, removing.version);
            await qc.invalidateQueries({ queryKey: ["notification-targets"] });
            setRemoving(null);
          }}
        >
          Os alarmes deixam de ser enviados para este destino.
        </Confirm>
      )}
    </>
  );
}

export default function Alarms() {
  return (
    <>
      <div className="page-head">
        <h1>Alarmes</h1>
      </div>
      <Tabs.Root defaultValue="abertos">
        <Tabs.List className="tabs-list" aria-label="Alarmes">
          <Tabs.Trigger value="abertos">Abertos</Tabs.Trigger>
          <Tabs.Trigger value="historico">Histórico</Tabs.Trigger>
          <Tabs.Trigger value="regras">Regras</Tabs.Trigger>
          <Tabs.Trigger value="destinos">Notificações</Tabs.Trigger>
        </Tabs.List>
        <Tabs.Content value="abertos" className="section">
          <Active />
        </Tabs.Content>
        <Tabs.Content value="historico" className="section">
          <History />
        </Tabs.Content>
        <Tabs.Content value="regras" className="section">
          <Definitions />
        </Tabs.Content>
        <Tabs.Content value="destinos" className="section">
          <Targets />
        </Tabs.Content>
      </Tabs.Root>
    </>
  );
}
