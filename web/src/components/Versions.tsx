/**
 * Versões (menu Melhorias, como no Chronos): o que mudou em cada versão, a instalada em
 * destaque, e a última conferência da atualização automática (com o backup feito antes
 * de instalar).
 */
import { useQuery } from "@tanstack/react-query";
import { get } from "../api/client";
import type { components } from "../api/schema";
import { fmtTime } from "./format";
import "./versions.css";

type Versions = components["schemas"]["Versions"];
type Entry = components["schemas"]["VersionEntry"];

const UPDATE_LABEL: Record<string, string> = {
  sem_token: "Atualização automática sem token: rode sudo morfeuctl atualizacao token",
  desligada: "Atualização automática desligada",
  em_dia: "Em dia com a última versão publicada",
  instalada: "Versão nova instalada sozinha",
  pulada: "Versão publicada pulada (foi revertida); espera a próxima",
  erro: "A última tentativa de atualizar falhou",
};

function fmtDate(d: string): string {
  const [y, m, day] = d.split("-");
  return y && m && day ? `${day}/${m}/${y}` : d;
}

function EntryBody({ e }: { e: Entry }) {
  return (
    <ul className="versions-list">
      {e.improvements.map((t, i) => (
        <li key={i}>{t}</li>
      ))}
    </ul>
  );
}

export function VersionsPanel() {
  const q = useQuery({
    queryKey: ["system", "versions"],
    queryFn: () => get<Versions>("system/versions"),
    refetchInterval: 60_000,
  });
  if (!q.data) return null;
  const { installed, items, update } = q.data;
  const [current, ...older] = items;
  return (
    <section className="versions" aria-labelledby="versions-title">
      <div className="versions-head">
        <h2 id="versions-title">Versão instalada</h2>
        <span className="versions-plate num" title="Versão instalada neste servidor">
          {installed}
        </span>
      </div>
      {update && (
        <p className={`versions-update ${update.result === "erro" ? "is-error" : ""}`}>
          {UPDATE_LABEL[update.result] ?? update.result}
          {update.result === "erro" && update.message ? `: ${update.message}` : ""}
          <span className="muted"> · conferido em {fmtTime(update.checked_at)}</span>
          {update.backup && (
            <span className="muted"> · backup antes de instalar em {update.backup}</span>
          )}
        </p>
      )}
      {current ? (
        <article className="versions-entry">
          <h3>
            {current.title}
            <span className="versions-meta num">
              {fmtDate(current.date)} · {current.version}
              {current.installed ? " · instalada" : ""}
            </span>
          </h3>
          <EntryBody e={current} />
        </article>
      ) : (
        <p className="muted">Sem registro de versões neste servidor.</p>
      )}
      {older.length > 0 && (
        <details className="versions-older">
          <summary>Versões anteriores ({older.length})</summary>
          {older.map((e) => (
            <article key={e.version + e.title} className="versions-entry">
              <h3>
                {e.title}
                <span className="versions-meta num">
                  {fmtDate(e.date)} · {e.version}
                </span>
              </h3>
              <EntryBody e={e} />
            </article>
          ))}
        </details>
      )}
    </section>
  );
}
