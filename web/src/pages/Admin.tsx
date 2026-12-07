/**
 * Administração: usuários (US-11.1), tokens de integração (US-11.3) e auditoria (US-11.2).
 */
import { useState } from "react";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, del, get, patch, post } from "../api/client";
import { useAuth } from "../auth/context";
import { Confirm, ErrorNotice, Field } from "../components/ui";
import { fmtTime } from "../components/format";
import "./editor.css";

const ROLE_LABEL: Record<string, string> = {
  admin: "Administrador",
  engineering: "Engenharia",
  operator: "Operador",
  viewer: "Somente leitura",
  integration: "Integração",
};

const USER_ROLES = ["admin", "engineering", "operator", "viewer"];

interface User {
  id: string;
  username: string;
  display_name: string;
  email: string | null;
  role: string;
  must_change_password: boolean;
  locked: boolean;
  locked_until: string | null;
  last_login_at: string | null;
  version: number;
}

/** Senha temporária: aparece uma única vez. */
function OneTime({ title, value, onClose }: { title: string; value: string; onClose: () => void }) {
  return (
    <div className="notice info" role="status">
      <p>
        <strong>{title}</strong> Copie agora: ela não aparece de novo.
      </p>
      <p>
        <code className="secret">{value}</code>{" "}
        <button className="btn ghost" onClick={() => void navigator.clipboard?.writeText(value)}>
          Copiar
        </button>
      </p>
      <button className="btn" onClick={onClose}>
        Já copiei
      </button>
    </div>
  );
}

export function Users() {
  const qc = useQueryClient();
  const { me } = useAuth();
  const q = useQuery({ queryKey: ["users"], queryFn: () => get<{ items: User[] }>("users") });
  const [form, setForm] = useState<{
    username: string;
    display_name: string;
    email: string;
    role: string;
  } | null>(null);
  const [err, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);
  const [temp, setTemp] = useState<{ who: string; pw: string } | null>(null);
  const [removing, setRemoving] = useState<User | null>(null);
  const refresh = () => qc.invalidateQueries({ queryKey: ["users"] });
  const run = async (f: () => Promise<void>) => {
    setOther(null);
    try {
      await f();
      await refresh();
    } catch (e) {
      setOther(e);
    }
  };

  const create = async () => {
    if (!form) return;
    setErr(null);
    try {
      const r = await post<{ user: User; temporary_password: string }>("users", {
        ...form,
        email: form.email || undefined,
      });
      setTemp({ who: r.user.username, pw: r.temporary_password });
      setForm(null);
      await refresh();
    } catch (e) {
      if (e instanceof ApiError && e.errors.length) setErr(e);
      else setOther(e);
    }
  };

  return (
    <>
      <div className="page-head">
        <h1>Usuários</h1>
        {!form && (
          <button
            className="btn primary"
            onClick={() => setForm({ username: "", display_name: "", email: "", role: "operator" })}
          >
            Novo usuário
          </button>
        )}
      </div>
      {temp && (
        <OneTime
          title={`Senha temporária de ${temp.who}.`}
          value={temp.pw}
          onClose={() => setTemp(null)}
        />
      )}
      <ErrorNotice error={other} />
      {form && (
        <div className="block">
          <div className="form-grid">
            {(["username", "display_name", "email"] as const).map((k) => (
              <Field
                key={k}
                label={{ username: "Login", display_name: "Nome", email: "E-mail (opcional)" }[k]}
                error={err?.fieldMessage(k)}
              >
                {(id, invalid) => (
                  <input
                    id={id}
                    aria-invalid={invalid}
                    value={form[k]}
                    onChange={(e) => setForm({ ...form, [k]: e.target.value })}
                  />
                )}
              </Field>
            ))}
            <Field label="Perfil">
              {(id) => (
                <select
                  id={id}
                  value={form.role}
                  onChange={(e) => setForm({ ...form, role: e.target.value })}
                >
                  {USER_ROLES.map((r) => (
                    <option key={r} value={r}>
                      {ROLE_LABEL[r]}
                    </option>
                  ))}
                </select>
              )}
            </Field>
          </div>
          <p className="muted">O usuário recebe uma senha temporária e troca no primeiro acesso.</p>
          <div className="row">
            <button className="btn ghost" onClick={() => setForm(null)}>
              Cancelar
            </button>
            <button className="btn primary" onClick={() => void create()}>
              Criar usuário
            </button>
          </div>
        </div>
      )}
      <table className="grid">
        <thead>
          <tr>
            <th>Usuário</th>
            <th>Perfil</th>
            <th>Situação</th>
            <th>Último acesso</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {(q.data?.items ?? []).map((u) => {
            const self = u.id === me?.user?.id;
            return (
              <tr key={u.id}>
                <td>
                  <strong>{u.display_name}</strong>
                  <div className="muted">{u.username}</div>
                </td>
                <td>
                  <select
                    aria-label={`Perfil de ${u.username}`}
                    value={u.role}
                    disabled={self}
                    onChange={(e) =>
                      void run(() => patch(`users/${u.id}`, { role: e.target.value }, u.version))
                    }
                  >
                    {USER_ROLES.map((r) => (
                      <option key={r} value={r}>
                        {ROLE_LABEL[r]}
                      </option>
                    ))}
                  </select>
                </td>
                <td>
                  {u.locked ? (
                    <strong>Bloqueado até {fmtTime(u.locked_until)}</strong>
                  ) : u.must_change_password ? (
                    "Aguardando troca de senha"
                  ) : (
                    "Ativo"
                  )}
                </td>
                <td className="num">
                  {u.last_login_at ? (
                    fmtTime(u.last_login_at)
                  ) : (
                    <span className="muted">Nunca</span>
                  )}
                </td>
                <td className="row">
                  {u.locked && (
                    <button
                      className="btn"
                      onClick={() => void run(() => post(`users/${u.id}/actions/unlock`))}
                    >
                      Desbloquear
                    </button>
                  )}
                  <button
                    className="btn ghost"
                    onClick={() =>
                      void run(async () => {
                        const r = await post<{ temporary_password: string }>(
                          `users/${u.id}/actions/reset-password`,
                        );
                        setTemp({ who: u.username, pw: r.temporary_password });
                      })
                    }
                  >
                    Nova senha
                  </button>
                  {!self && (
                    <button className="btn ghost" onClick={() => setRemoving(u)}>
                      Remover
                    </button>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {removing && (
        <Confirm
          open
          onOpenChange={(v) => !v && setRemoving(null)}
          title={`Remover ${removing.display_name}?`}
          actionLabel="Remover usuário"
          danger
          onConfirm={async () => {
            await del(`users/${removing.id}`, removing.version);
            setRemoving(null);
            await refresh();
          }}
        >
          A pessoa perde o acesso na hora. O que ela fez continua na auditoria.
        </Confirm>
      )}
    </>
  );
}

interface Token {
  id: string;
  name: string;
  prefix: string;
  role: string;
  permissions: string[];
  created_by: string;
  created_at: string;
  expires_at: string | null;
  last_used_at: string | null;
  revoked_at: string | null;
}

const INTEGRATION_PERMS: [string, string][] = [
  ["channel.read", "Ler canais e alarmes"],
  ["channel.splice", "Disparar breaks SCTE-35"],
  ["channel.start_stop", "Pôr e tirar canais do ar"],
  ["alarm.ack", "Reconhecer alarmes"],
];

export function Tokens() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: ["tokens"], queryFn: () => get<{ items: Token[] }>("tokens") });
  const [form, setForm] = useState<{
    name: string;
    role: string;
    permissions: string[];
    expires: string;
  } | null>(null);
  const [err, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);
  const [created, setCreated] = useState<{ name: string; token: string } | null>(null);
  const [revoking, setRevoking] = useState<Token | null>(null);
  const create = async () => {
    if (!form) return;
    setErr(null);
    setOther(null);
    try {
      const r = await post<{ token: string }>("tokens", {
        name: form.name,
        role: form.role,
        permissions: form.role === "integration" ? form.permissions : [],
        expires_at: form.expires ? new Date(form.expires).toISOString() : undefined,
      });
      setCreated({ name: form.name, token: r.token });
      setForm(null);
      await qc.invalidateQueries({ queryKey: ["tokens"] });
    } catch (e) {
      if (e instanceof ApiError && e.errors.length) setErr(e);
      else setOther(e);
    }
  };
  const items = q.data?.items ?? [];
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Tokens de integração</h1>
          <p className="muted">
            Para automação e playout chamarem a API. Use o perfil mais restrito que resolve.
          </p>
        </div>
        {!form && (
          <button
            className="btn primary"
            onClick={() =>
              setForm({ name: "", role: "integration", permissions: ["channel.read"], expires: "" })
            }
          >
            Novo token
          </button>
        )}
      </div>
      {created && (
        <OneTime
          title={`Token ${created.name}.`}
          value={created.token}
          onClose={() => setCreated(null)}
        />
      )}
      <ErrorNotice error={other} />
      {form && (
        <div className="block">
          <div className="form-grid">
            <Field
              label="Nome"
              hint="Quem usa: ex. playout-master."
              error={err?.fieldMessage("name")}
            >
              {(id, invalid) => (
                <input
                  id={id}
                  aria-invalid={invalid}
                  value={form.name}
                  onChange={(e) => setForm({ ...form, name: e.target.value })}
                />
              )}
            </Field>
            <Field label="Perfil">
              {(id) => (
                <select
                  id={id}
                  value={form.role}
                  onChange={(e) => setForm({ ...form, role: e.target.value })}
                >
                  {["integration", "viewer", "operator"].map((r) => (
                    <option key={r} value={r}>
                      {ROLE_LABEL[r]}
                    </option>
                  ))}
                </select>
              )}
            </Field>
            <Field label="Expira em (opcional)" error={err?.fieldMessage("expires_at")}>
              {(id, invalid) => (
                <input
                  id={id}
                  type="date"
                  aria-invalid={invalid}
                  value={form.expires}
                  onChange={(e) => setForm({ ...form, expires: e.target.value })}
                />
              )}
            </Field>
          </div>
          {form.role === "integration" && (
            <fieldset className="block">
              <legend>Pode</legend>
              {INTEGRATION_PERMS.map(([p, label]) => (
                <label key={p} className="check">
                  <input
                    type="checkbox"
                    checked={form.permissions.includes(p)}
                    onChange={(e) =>
                      setForm({
                        ...form,
                        permissions: e.target.checked
                          ? [...form.permissions, p]
                          : form.permissions.filter((x) => x !== p),
                      })
                    }
                  />
                  {label}
                </label>
              ))}
              {err?.fieldMessage("permissions") && (
                <p className="error">{err.fieldMessage("permissions")}</p>
              )}
            </fieldset>
          )}
          <div className="row">
            <button className="btn ghost" onClick={() => setForm(null)}>
              Cancelar
            </button>
            <button className="btn primary" onClick={() => void create()}>
              Criar token
            </button>
          </div>
        </div>
      )}
      {q.isSuccess && items.length === 0 && !form && <p className="muted">Nenhum token.</p>}
      <table className="grid">
        <tbody>
          {items.map((t) => (
            <tr key={t.id}>
              <td>
                <strong>{t.name}</strong>
                <div className="muted">
                  <code>{t.prefix}…</code> · criado por {t.created_by}
                </div>
              </td>
              <td>
                {ROLE_LABEL[t.role] ?? t.role}
                {t.role === "integration" && (
                  <div className="muted">{t.permissions.join(", ")}</div>
                )}
              </td>
              <td className="num">
                {t.last_used_at ? (
                  `Usado ${fmtTime(t.last_used_at)}`
                ) : (
                  <span className="muted">Nunca usado</span>
                )}
              </td>
              <td>
                {t.revoked_at ? (
                  <span className="muted">Revogado {fmtTime(t.revoked_at)}</span>
                ) : t.expires_at && t.expires_at < new Date().toISOString() ? (
                  <span className="muted">Expirado</span>
                ) : (
                  <button className="btn ghost" onClick={() => setRevoking(t)}>
                    Revogar
                  </button>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {revoking && (
        <Confirm
          open
          onOpenChange={(v) => !v && setRevoking(null)}
          title={`Revogar ${revoking.name}?`}
          actionLabel="Revogar token"
          danger
          onConfirm={async () => {
            await del(`tokens/${revoking.id}`);
            setRevoking(null);
            await qc.invalidateQueries({ queryKey: ["tokens"] });
          }}
        >
          Quem usa este token perde o acesso na hora.
        </Confirm>
      )}
    </>
  );
}

interface AuditRow {
  seq: number;
  at: string;
  actor_type: string;
  actor_name: string | null;
  ip: string | null;
  action: string;
  object_type: string | null;
  object_id: string | null;
  before: string | null;
  after: string | null;
}

export function Audit() {
  const [action, setAction] = useState("");
  const [from, setFrom] = useState("");
  const [open, setOpen] = useState<number | null>(null);
  const params = () => {
    const p = new URLSearchParams();
    if (action) p.set("action", action.trim());
    if (from) p.set("from", new Date(from).toISOString());
    return p;
  };
  const q = useInfiniteQuery({
    queryKey: ["audit", action, from],
    initialPageParam: "",
    queryFn: ({ pageParam }) => {
      const p = params();
      p.set("limit", "100");
      if (pageParam) p.set("cursor", pageParam);
      return get<{ items: AuditRow[]; next_cursor: string | null }>(`audit?${p}`);
    },
    getNextPageParam: (l) => l.next_cursor ?? undefined,
  });
  const verify = useQuery({
    queryKey: ["audit-verify"],
    queryFn: () => get<{ ok: boolean; checked: number; first_bad_seq?: number }>("audit/verify"),
    enabled: false,
  });
  const items = q.data?.pages.flatMap((p) => p.items) ?? [];
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Auditoria</h1>
          <p className="muted">
            Toda mudança de configuração, acesso e ação no ar. Os registros são encadeados e não
            podem ser alterados.
          </p>
        </div>
        <div className="row">
          <button className="btn" onClick={() => void verify.refetch()}>
            Conferir integridade
          </button>
          <a className="btn" href={`/api/v1/audit/export.csv?${params()}`}>
            Exportar CSV
          </a>
        </div>
      </div>
      {verify.data &&
        (verify.data.ok ? (
          <div className="notice info">
            Cadeia íntegra: {verify.data.checked} registros conferidos.
          </div>
        ) : (
          <div className="notice error" role="alert">
            A cadeia está quebrada a partir do registro {verify.data.first_bad_seq}. Avise a
            engenharia.
          </div>
        ))}
      <div className="form-grid filters">
        <Field label="Ação" hint="Ex.: channel.stop, auth.login">
          {(id) => <input id={id} value={action} onChange={(e) => setAction(e.target.value)} />}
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
      <table className="grid">
        <thead>
          <tr>
            <th>Quando</th>
            <th>Quem</th>
            <th>Ação</th>
            <th>Objeto</th>
          </tr>
        </thead>
        <tbody>
          {items.map((r) => (
            <tr
              key={r.seq}
              onClick={() => setOpen(open === r.seq ? null : r.seq)}
              className="clickable"
            >
              <td className="num">{fmtTime(r.at)}</td>
              <td>
                {r.actor_name ?? r.actor_type}
                {r.ip && <div className="muted">{r.ip}</div>}
              </td>
              <td>
                <code>{r.action}</code>
              </td>
              <td>
                {r.object_type} {r.object_id && <span className="muted">{r.object_id}</span>}
                {open === r.seq && (r.before || r.after) && (
                  <pre className="diff">
                    {r.before && `antes: ${r.before}\n`}
                    {r.after && `depois: ${r.after}`}
                  </pre>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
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
