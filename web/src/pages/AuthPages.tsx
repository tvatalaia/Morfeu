/** Entrada no painel: assistente inicial (Fluxo 1), login e troca de senha. */
import { useState, type FormEvent } from "react";
import { ApiError, post } from "../api/client";
import { useAuth } from "../auth/context";
import { ErrorNotice, TextField } from "../components/ui";
import "./auth.css";

function Frame({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="auth-frame">
      <div className="auth-card">
        <div className="auth-brand">
          Morfeu <span className="muted">Televisão Atalaia</span>
        </div>
        <h1>{title}</h1>
        {children}
      </div>
    </div>
  );
}

export function Login() {
  const { login } = useAuth();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [err, setErr] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    try {
      await login(username.trim(), password);
    } catch (x) {
      setErr(x);
    } finally {
      setBusy(false);
    }
  };
  const locked = err instanceof ApiError && err.code === "ACCOUNT_LOCKED";
  return (
    <Frame title="Entrar">
      <form onSubmit={submit}>
        <TextField
          label="Usuário"
          autoComplete="username"
          value={username}
          onChange={(e) => setUsername(e.target.value)}
          required
        />
        <TextField
          label="Senha"
          type="password"
          autoComplete="current-password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          required
        />
        {locked ? (
          <div className="notice error" role="alert">
            Conta bloqueada depois de várias tentativas. Espere 15 minutos ou peça a um
            administrador para desbloquear.
          </div>
        ) : (
          <ErrorNotice error={err} />
        )}
        <button className="btn primary" disabled={busy}>
          Entrar
        </button>
      </form>
    </Frame>
  );
}

const PW_HINT = "Pelo menos 12 caracteres; uma frase longa funciona melhor que símbolos.";

export function ChangePassword() {
  const { refresh, logout } = useAuth();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [repeat, setRepeat] = useState("");
  const [err, setErr] = useState<unknown>(null);
  const mismatch = repeat.length > 0 && repeat !== next;
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (mismatch) return;
    setErr(null);
    try {
      await post("auth/password", { current_password: current, new_password: next });
      await refresh();
    } catch (x) {
      setErr(x);
    }
  };
  const fieldErr = err instanceof ApiError ? err.fieldMessage("new_password") : undefined;
  return (
    <Frame title="Troque a senha temporária">
      <p className="muted">
        É o primeiro acesso com esta senha. Escolha uma senha sua para continuar.
      </p>
      <form onSubmit={submit}>
        <TextField
          label="Senha atual"
          type="password"
          autoComplete="current-password"
          value={current}
          onChange={(e) => setCurrent(e.target.value)}
          required
        />
        <TextField
          label="Nova senha"
          type="password"
          autoComplete="new-password"
          hint={PW_HINT}
          error={fieldErr}
          value={next}
          onChange={(e) => setNext(e.target.value)}
          required
        />
        <TextField
          label="Repita a nova senha"
          type="password"
          autoComplete="new-password"
          error={mismatch ? "As senhas não conferem" : undefined}
          value={repeat}
          onChange={(e) => setRepeat(e.target.value)}
          required
        />
        {!fieldErr && <ErrorNotice error={err} />}
        <div className="row">
          <button className="btn primary" disabled={mismatch}>
            Trocar senha
          </button>
          <button type="button" className="btn ghost" onClick={() => void logout()}>
            Sair
          </button>
        </div>
      </form>
    </Frame>
  );
}

export function Setup() {
  const { login } = useAuth();
  const [form, setForm] = useState({
    username: "admin",
    display_name: "",
    password: "",
    email: "",
  });
  const [err, setErr] = useState<unknown>(null);
  const set = (k: keyof typeof form) => (e: React.ChangeEvent<HTMLInputElement>) =>
    setForm({ ...form, [k]: e.target.value });
  const fe = (f: string) => (err instanceof ApiError ? err.fieldMessage(`admin.${f}`) : undefined);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setErr(null);
    try {
      await post("setup", {
        admin: { ...form, email: form.email || undefined },
        timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      });
      await login(form.username, form.password);
    } catch (x) {
      setErr(x);
    }
  };
  return (
    <Frame title="Primeira configuração">
      <p>
        Este servidor ainda não tem administrador. Crie a conta que vai cadastrar os usuários, os
        canais e os destinos de alarme.
      </p>
      <form onSubmit={submit}>
        <TextField
          label="Usuário"
          value={form.username}
          onChange={set("username")}
          error={fe("username")}
          required
        />
        <TextField
          label="Nome de exibição"
          value={form.display_name}
          onChange={set("display_name")}
          error={fe("display_name")}
          required
        />
        <TextField
          label="E-mail (opcional)"
          type="email"
          value={form.email}
          onChange={set("email")}
          error={fe("email")}
        />
        <TextField
          label="Senha"
          type="password"
          autoComplete="new-password"
          hint={PW_HINT}
          value={form.password}
          onChange={set("password")}
          error={fe("password")}
          required
        />
        <ErrorNotice error={err instanceof ApiError && err.errors.length ? null : err} />
        <button className="btn primary">Criar administrador</button>
      </form>
    </Frame>
  );
}
