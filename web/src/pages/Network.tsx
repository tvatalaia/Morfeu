/**
 * Sistema → Rede (US-1.2): cada interface com IP, velocidade, link e papel. O papel
 * separa a rede de gestão (painel) da de mídia (vídeo), como nos appliances.
 */
import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { api } from "../api/client";
import { ROLE_LABEL, speedText, useNetwork, type Nic } from "../api/network";
import { useAuth } from "../auth/context";
import { ErrorNotice } from "../components/ui";

export default function Network() {
  const { can } = useAuth();
  const edit = can("system.configure");
  const qc = useQueryClient();
  const q = useNetwork();
  const [draft, setDraft] = useState<Record<string, Nic["role"]>>({});
  const save = useMutation({
    mutationFn: () =>
      api("PATCH", "system/network", {
        body: {
          interfaces: Object.entries(draft).map(([name, role]) => ({ name, role })),
        },
      }),
    onSuccess: () => {
      setDraft({});
      void qc.invalidateQueries({ queryKey: ["network"] });
    },
  });
  const items = q.data?.items ?? [];
  const changed = Object.keys(draft).length > 0;
  return (
    <section aria-labelledby="rede" className="net-section">
      <h2 id="rede">Rede</h2>
      <p className="muted">
        Gestão é a rede do painel; mídia é a do vídeo. Saídas e entradas UDP/RTP só podem usar
        interfaces de mídia, e uma de mídia sem link abre o alarme REDE_SEM_LINK.
      </p>
      {q.isError && <ErrorNotice error={q.error} />}
      {q.data && items.length === 0 && (
        <p className="muted">Nenhuma interface de rede encontrada.</p>
      )}
      {items.length > 0 && (
        <table className="grid">
          <thead>
            <tr>
              <th>Interface</th>
              <th>Endereços</th>
              <th>Velocidade</th>
              <th>Link</th>
              <th>Papel</th>
            </tr>
          </thead>
          <tbody>
            {items.map((n) => {
              const role = draft[n.name] ?? n.role;
              return (
                <tr key={n.name}>
                  <th>{n.name}</th>
                  <td>
                    {n.addresses.length === 0 ? (
                      <span className="muted">Sem IP</span>
                    ) : (
                      n.addresses.map((a) => <div key={a}>{a}</div>)
                    )}
                  </td>
                  <td className="num">{speedText(n.speed_mbps)}</td>
                  <td>
                    {!n.present ? (
                      <strong>Não encontrada</strong>
                    ) : n.link ? (
                      "Com link"
                    ) : (
                      <strong>Sem link</strong>
                    )}
                  </td>
                  <td>
                    {edit ? (
                      <select
                        aria-label={`Papel de ${n.name}`}
                        value={role}
                        onChange={(e) =>
                          setDraft((d) => ({ ...d, [n.name]: e.target.value as Nic["role"] }))
                        }
                      >
                        {Object.entries(ROLE_LABEL).map(([v, t]) => (
                          <option key={v} value={v}>
                            {t}
                          </option>
                        ))}
                      </select>
                    ) : (
                      ROLE_LABEL[n.role]
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {save.isError && <ErrorNotice error={save.error} />}
      {edit && items.length > 0 && (
        <div className="row">
          <button
            type="button"
            className="btn primary"
            disabled={!changed || save.isPending}
            onClick={() => save.mutate()}
          >
            Salvar papéis
          </button>
          {changed && (
            <button type="button" className="btn ghost" onClick={() => setDraft({})}>
              Descartar
            </button>
          )}
        </div>
      )}
    </section>
  );
}
