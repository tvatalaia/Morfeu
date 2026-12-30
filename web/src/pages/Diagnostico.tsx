/**
 * Menu Diagnóstico: verificações do servidor sem abrir o terminal (GPU, processos,
 * canais no systemd, carga, disco, rede). A lista é fixa no servidor: o painel só pede
 * "rode a verificação X" e mostra a saída. Cada execução fica na auditoria.
 */
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { errorText, get, post } from "../api/client";
import type { components } from "../api/schema";
import { fmtTime } from "../components/format";
import "./diagnostico.css";

type Check = components["schemas"]["DiagnosticCheck"];
type Result = components["schemas"]["DiagnosticResult"];

interface Run {
  busy: boolean;
  result?: Result;
  error?: string;
}

function CheckCard({ c, run, onRun }: { c: Check; run: Run | undefined; onRun: () => void }) {
  const r = run?.result;
  const failed = r && r.exit_code !== 0;
  return (
    <article className="diag-check" aria-labelledby={`diag-${c.id}`}>
      <div className="diag-check-head">
        <div>
          <h3 id={`diag-${c.id}`}>{c.title}</h3>
          <p className="muted">{c.description}</p>
        </div>
        <button className="btn" onClick={onRun} disabled={run?.busy}>
          {run?.busy ? "Executando…" : r ? "Executar de novo" : "Executar"}
        </button>
      </div>
      {run?.error && <div className="notice error">{run.error}</div>}
      {r && (
        <>
          <p className={`diag-meta num ${failed ? "is-failed" : ""}`}>
            {fmtTime(r.ran_at)} · {(r.duration_ms / 1000).toFixed(1)} s
            {failed
              ? r.exit_code === null
                ? " · não concluiu"
                : ` · terminou com erro (código ${r.exit_code})`
              : " · concluído"}
            {r.truncated ? " · saída cortada em 64 KB" : ""}
          </p>
          <pre className="diag-output" tabIndex={0} aria-label={`Saída de ${c.title}`}>
            {r.output || "(sem saída)"}
          </pre>
        </>
      )}
    </article>
  );
}

export default function Diagnostico() {
  const q = useQuery({
    queryKey: ["system", "diagnostics"],
    queryFn: () => get<{ items: Check[] }>("system/diagnostics"),
  });
  const [runs, setRuns] = useState<Record<string, Run>>({});
  const items = q.data?.items ?? [];

  const runOne = async (id: string) => {
    setRuns((s) => ({ ...s, [id]: { ...s[id], busy: true, error: undefined } }));
    try {
      const result = await post<Result>(`system/diagnostics/${id}/run`);
      setRuns((s) => ({ ...s, [id]: { busy: false, result } }));
    } catch (e) {
      setRuns((s) => ({ ...s, [id]: { ...s[id], busy: false, error: errorText(e) } }));
    }
  };
  const runAll = async () => {
    // uma de cada vez: o servidor aceita no máximo duas ao mesmo tempo
    for (const c of items) await runOne(c.id);
  };
  const anyBusy = Object.values(runs).some((r) => r.busy);
  const groups = [...new Set(items.map((c) => c.group))];

  return (
    <>
      <div className="page-head">
        <div>
          <h1>Diagnóstico</h1>
          <p className="muted">
            Verificações do servidor sem abrir o terminal. Só leitura: nada aqui muda o servidor nem
            os canais.
          </p>
        </div>
        <button className="btn primary" onClick={runAll} disabled={anyBusy || items.length === 0}>
          Executar todas
        </button>
      </div>
      {q.isError && <div className="notice error">{errorText(q.error)}</div>}
      {groups.map((g) => (
        <section key={g} className="diag-group" aria-labelledby={`grp-${g}`}>
          <h2 id={`grp-${g}`}>{g}</h2>
          {items
            .filter((c) => c.group === g)
            .map((c) => (
              <CheckCard key={c.id} c={c} run={runs[c.id]} onRun={() => void runOne(c.id)} />
            ))}
        </section>
      ))}
    </>
  );
}
