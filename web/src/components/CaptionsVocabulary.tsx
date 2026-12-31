/**
 * Legenda automática (Calíope) no menu Sistema: se está instalada, o modelo, onde roda
 * e o vocabulário da emissora (nomes que o reconhecimento deve acertar e correções).
 */
import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { errorText, get, put } from "../api/client";
import type { components } from "../api/schema";
import { parseFixes, parseTerms } from "./captionsVocab";

type Engine = components["schemas"]["CaptionsEngine"];
type Vocabulary = components["schemas"]["CaptionsVocabulary"];

const fixesText = (v?: Vocabulary) => (v?.fixes ?? []).map(([a, b]) => `${a} => ${b}`).join("\n");
const termsText = (v?: Vocabulary) => (v?.terms ?? []).join("\n");

export default function CaptionsVocabulary({ canEdit }: { canEdit: boolean }) {
  const qc = useQueryClient();
  const q = useQuery({
    queryKey: ["system", "captions"],
    queryFn: ({ signal }) => get<Engine>("system/captions", signal),
  });
  return (
    <section aria-labelledby="caliope-h">
      <h2 id="caliope-h">Legenda automática</h2>
      {q.isError && (
        <div className="notice error" role="alert">
          {errorText(q.error)}
        </div>
      )}
      {q.data && (
        <>
          <table className="grid">
            <tbody>
              <tr>
                <th>Motor</th>
                <td>
                  {q.data.installed ? (
                    "Instalado"
                  ) : (
                    <>
                      <strong>Não instalado.</strong> No servidor:{" "}
                      <code>sudo morfeuctl legenda instalar</code>
                    </>
                  )}
                </td>
              </tr>
              <tr>
                <th>Modelo</th>
                <td className="num">{q.data.model}</td>
              </tr>
              <tr>
                <th>Onde roda</th>
                <td>{q.data.device === "cuda" ? "GPU NVIDIA" : "Processador (sem GPU)"}</td>
              </tr>
            </tbody>
          </table>
          {/* key: recomeça o formulário quando os dados do servidor mudam */}
          <VocabularyForm
            key={JSON.stringify(q.data.vocabulary)}
            initial={q.data.vocabulary}
            canEdit={canEdit}
            onSaved={() => void qc.invalidateQueries({ queryKey: ["system", "captions"] })}
          />
        </>
      )}
    </section>
  );
}

function VocabularyForm({
  initial,
  canEdit,
  onSaved,
}: {
  initial: Vocabulary;
  canEdit: boolean;
  onSaved: () => void;
}) {
  const [terms, setTerms] = useState(() => termsText(initial));
  const [fixes, setFixes] = useState(() => fixesText(initial));
  const [msg, setMsg] = useState<{ text: string; error: boolean } | null>(null);
  const [busy, setBusy] = useState(false);

  const save = async () => {
    setBusy(true);
    setMsg(null);
    try {
      await put("system/captions/vocabulary", {
        terms: parseTerms(terms),
        fixes: parseFixes(fixes),
      });
      setMsg({
        text: "Vocabulário salvo. Os canais no ar já usam a partir da próxima frase.",
        error: false,
      });
      onSaved();
    } catch (e) {
      setMsg({ text: errorText(e), error: true });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="caliope-vocab">
      <div className="field">
        <label htmlFor="caliope-terms">Nomes da emissora</label>
        <textarea
          id="caliope-terms"
          rows={6}
          value={terms}
          readOnly={!canEdit}
          onChange={(e) => setTerms(e.target.value)}
          placeholder={"Atalaia\nAracaju\nNome do apresentador"}
          aria-describedby="caliope-terms-hint"
        />
        <small id="caliope-terms-hint" className="muted">
          Um por linha: apresentadores, repórteres, bairros, programas. O reconhecimento passa a
          preferir essas grafias.
        </small>
      </div>
      <div className="field">
        <label htmlFor="caliope-fixes">Correções</label>
        <textarea
          id="caliope-fixes"
          rows={6}
          value={fixes}
          readOnly={!canEdit}
          onChange={(e) => setFixes(e.target.value)}
          placeholder={"atalaya => Atalaia"}
          aria-describedby="caliope-fixes-hint"
        />
        <small id="caliope-fixes-hint" className="muted">
          Uma por linha, no formato <code>errado =&gt; certo</code>. Vale para palavras inteiras.
        </small>
      </div>
      {msg && (
        <div className={`notice ${msg.error ? "error" : "info"}`} role="status">
          {msg.text}
        </div>
      )}
      {canEdit && (
        <button className="btn primary" onClick={() => void save()} disabled={busy}>
          {busy ? "Salvando…" : "Salvar vocabulário"}
        </button>
      )}
    </div>
  );
}
