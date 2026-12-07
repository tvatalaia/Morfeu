/** Peças compartilhadas do painel. */
import * as Dialog from "@radix-ui/react-dialog";
import { useId, useState, type ReactNode, type InputHTMLAttributes } from "react";
import { ApiError, errorText } from "../api/client";
import { STATE_LABEL, SEVERITY_LABEL, type ChannelState, type Severity } from "../api/types";
import "./ui.css";

/**
 * Lâmpada de tally com o nome do estado. Vermelho só para "no ar" (convenção da sala de
 * controle); o texto sempre acompanha a cor.
 */
export function Tally({ state }: { state: ChannelState }) {
  return (
    <span className={`tally tally-${state}`}>
      <span className="lamp" aria-hidden="true" />
      {STATE_LABEL[state]}
    </span>
  );
}

export function SeverityTag({ severity }: { severity: Severity }) {
  return <span className={`sev sev-${severity}`}>{SEVERITY_LABEL[severity]}</span>;
}

/** Campo com rótulo, dica e o erro que a API devolveu para ele. */
export function Field({
  label,
  hint,
  error,
  children,
}: {
  label: string;
  hint?: string;
  error?: string;
  children: (id: string, invalid: boolean, describedBy?: string) => ReactNode;
}) {
  const id = useId();
  const errId = `${id}-err`;
  const hintId = `${id}-hint`;
  const describedBy =
    [error ? errId : "", hint ? hintId : ""].filter(Boolean).join(" ") || undefined;
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {children(id, Boolean(error), describedBy)}
      {hint && (
        <span id={hintId} className="hint">
          {hint}
        </span>
      )}
      {error && (
        <span id={errId} className="error" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

/** Atalho para um `input` dentro de `Field`. */
export function TextField(
  props: { label: string; hint?: string; error?: string } & InputHTMLAttributes<HTMLInputElement>,
) {
  const { label, hint, error, ...rest } = props;
  return (
    <Field label={label} hint={hint} error={error}>
      {(id, invalid, describedBy) => (
        <input id={id} aria-invalid={invalid} aria-describedby={describedBy} {...rest} />
      )}
    </Field>
  );
}

/** Aviso de erro geral (o que não é de um campo). */
export function ErrorNotice({ error }: { error: unknown }) {
  if (!error) return null;
  const fieldErrors = error instanceof ApiError ? error.errors : [];
  // um problema só: a mensagem dele é mais útil que o resumo ("1 campo inválido")
  if (fieldErrors.length === 1) {
    return (
      <div className="notice error" role="alert">
        <strong>{fieldErrors[0].message}</strong>
      </div>
    );
  }
  return (
    <div className="notice error" role="alert">
      <strong>{errorText(error)}</strong>
      {fieldErrors.length > 1 && (
        <ul>
          {fieldErrors.map((e) => (
            <li key={e.field + e.code}>{e.message}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

/**
 * Confirmação de uma ação que tira algo do ar: o botão só libera quando o nome digitado
 * é exatamente o do canal (User Flow 8).
 */
export function ConfirmByName({
  open,
  onOpenChange,
  title,
  warning,
  name,
  actionLabel,
  onConfirm,
}: {
  open: boolean;
  onOpenChange: (v: boolean) => void;
  title: string;
  warning: ReactNode;
  name: string;
  actionLabel: string;
  onConfirm: () => Promise<void>;
}) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<unknown>(null);
  const close = (v: boolean) => {
    if (!v) {
      setTyped("");
      setErr(null);
    }
    onOpenChange(v);
  };
  return (
    <Dialog.Root open={open} onOpenChange={close}>
      <Dialog.Portal>
        <Dialog.Overlay className="dialog-overlay" />
        <Dialog.Content className="dialog">
          <Dialog.Title>{title}</Dialog.Title>
          <Dialog.Description asChild>
            <div>{warning}</div>
          </Dialog.Description>
          <TextField
            label={`Digite "${name}" para confirmar`}
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            autoComplete="off"
          />
          <ErrorNotice error={err} />
          <div className="actions">
            <Dialog.Close className="btn ghost">Cancelar</Dialog.Close>
            <button
              className="btn danger"
              disabled={typed !== name || busy}
              onClick={async () => {
                setBusy(true);
                setErr(null);
                try {
                  await onConfirm();
                  close(false);
                } catch (e) {
                  setErr(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {actionLabel}
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** Diálogo simples de confirmação. */
export function Confirm({
  open,
  onOpenChange,
  title,
  children,
  actionLabel,
  danger,
  onConfirm,
}: {
  open: boolean;
  onOpenChange: (v: boolean) => void;
  title: string;
  children: ReactNode;
  actionLabel: string;
  danger?: boolean;
  onConfirm: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<unknown>(null);
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="dialog-overlay" />
        <Dialog.Content className="dialog">
          <Dialog.Title>{title}</Dialog.Title>
          <Dialog.Description asChild>
            <div>{children}</div>
          </Dialog.Description>
          <ErrorNotice error={err} />
          <div className="actions">
            <Dialog.Close className="btn ghost">Cancelar</Dialog.Close>
            <button
              className={danger ? "btn danger" : "btn primary"}
              disabled={busy}
              onClick={async () => {
                setBusy(true);
                setErr(null);
                try {
                  await onConfirm();
                  onOpenChange(false);
                } catch (e) {
                  setErr(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {actionLabel}
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/**
 * Medidor de áudio vertical em dBFS (−60 a 0), com a faixa de alinhamento EBU em −18
 * e o topo em vermelho a partir de −6.
 */
export function Meter({ dbfs, label }: { dbfs: number; label: string }) {
  const clamped = Math.max(-60, Math.min(0, dbfs));
  const pct = ((clamped + 60) / 60) * 100;
  return (
    <div
      className="meter"
      role="meter"
      aria-label={`Nível da faixa ${label}`}
      aria-valuemin={-60}
      aria-valuemax={0}
      aria-valuenow={Math.round(clamped)}
    >
      {/* a escala de cores fica fixa no medidor; a capa esconde o que está acima do nível */}
      <div className="meter-cover" style={{ height: `${100 - pct}%` }} />
      <div className="meter-ref" aria-hidden="true" />
      <span className="meter-label num">{label}</span>
    </div>
  );
}

/** Série pequena (24 h de 1 min) em SVG, com mínimo e máximo sombreados. */
export function Sparkline({
  points,
  label,
  unit,
  height = 64,
}: {
  points: { avg: number; min: number; max: number }[];
  label: string;
  unit: string;
  height?: number;
}) {
  const w = 320;
  if (points.length < 2) {
    return <p className="muted">Sem dados suficientes de {label.toLowerCase()} ainda.</p>;
  }
  const hi = Math.max(...points.map((p) => p.max), 1);
  const x = (i: number) => (i / (points.length - 1)) * w;
  const y = (v: number) => height - (v / hi) * (height - 4) - 2;
  const band =
    points.map((p, i) => `${x(i)},${y(p.max)}`).join(" ") +
    " " +
    points
      .map((p, i) => `${x(i)},${y(p.min)}`)
      .reverse()
      .join(" ");
  const line = points.map((p, i) => `${x(i)},${y(p.avg)}`).join(" ");
  const last = points[points.length - 1].avg;
  return (
    <figure className="spark">
      <figcaption>
        {label}: <span className="num">{last.toFixed(1)}</span> {unit}
      </figcaption>
      <svg viewBox={`0 0 ${w} ${height}`} role="img" aria-label={`${label}, últimas 24 horas`}>
        <polygon points={band} className="spark-band" />
        <polyline points={line} className="spark-line" />
      </svg>
    </figure>
  );
}
