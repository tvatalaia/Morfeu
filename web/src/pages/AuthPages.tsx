/** Entrada no painel: assistente inicial (Fluxo 1), login e troca de senha. */
import { useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ApiError, get, post } from "../api/client";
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

interface SetupHardware {
  emulation: boolean;
  cpu_cores: number;
  decklink: { device: number; model: string; ports: number }[];
  gpus: {
    index: number;
    name: string;
    mem_total_mib: number;
    driver: string | null;
    nvenc: boolean;
  }[];
}

/** Etapa 1 do assistente (US-1.1): o que o servidor encontrou. */
function HardwareStep({ onNext }: { onNext: () => void }) {
  const q = useQuery({
    queryKey: ["setup"],
    queryFn: () => get<{ completed: boolean; hardware?: SetupHardware }>("setup"),
    refetchInterval: 5_000,
  });
  const hw = q.data?.hardware;
  return (
    <Frame title="Primeira configuração">
      <p>
        Etapa 1 de 2: confira se as placas foram reconhecidas. Se faltar alguma, confira o driver
        (Desktop Video da Blackmagic e o driver NVIDIA) antes de continuar.
      </p>
      {!hw && !q.isError && <p className="muted">Procurando o hardware…</p>}
      {q.isError && <ErrorNotice error={q.error} />}
      {hw && (
        <>
          {hw.emulation && (
            <div className="notice info">
              Modo de emulação: as portas SDI são simuladas e nada vai para o ar.
            </div>
          )}
          <h2>Placas de vídeo SDI</h2>
          {hw.decklink.length === 0 ? (
            <div className="notice error">
              Nenhuma placa DeckLink encontrada. Entradas e saídas SDI ficam indisponíveis; canais
              só por rede (SRT, UDP, HLS).
            </div>
          ) : (
            <ul className="hw-list">
              {hw.decklink.map((d) => (
                <li key={d.device}>
                  <strong>{d.model}</strong> <span>{d.ports} portas SDI</span>
                </li>
              ))}
            </ul>
          )}
          <h2>GPU</h2>
          {hw.gpus.length === 0 ? (
            <div className="notice error">
              Nenhuma GPU NVIDIA encontrada: a codificação vai usar a CPU ({hw.cpu_cores} núcleos),
              com menos canais por servidor.
            </div>
          ) : (
            <ul className="hw-list">
              {hw.gpus.map((g) => (
                <li key={g.index}>
                  <strong>{g.name}</strong>{" "}
                  <span>
                    {Math.round(g.mem_total_mib / 1024)} GiB
                    {g.driver ? `, driver ${g.driver}` : ""},{" "}
                    {g.nvenc ? "NVENC disponível" : "sem NVENC"}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <button className="btn primary" disabled={!hw} onClick={onNext}>
        Continuar
      </button>
    </Frame>
  );
}

export function Setup() {
  const [step, setStep] = useState<"hardware" | "admin">("hardware");
  if (step === "hardware") return <HardwareStep onNext={() => setStep("admin")} />;
  return <AdminStep />;
}

function AdminStep() {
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
        Etapa 2 de 2. Este servidor ainda não tem administrador. Crie a conta que vai cadastrar os
        usuários, os canais e os destinos de alarme.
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
