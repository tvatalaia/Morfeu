/**
 * Presets (US-8.1, US-8.2): lista, renomeia, remove, cria canal a partir de um preset,
 * e exporta/importa a configuração inteira (US-8.3).
 */
import { useRef, useState } from "react";
import { useNavigate } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, api, del, get, patch } from "../api/client";
import { TYPE_LABEL, type ChannelType } from "../api/types";
import { useAuth } from "../auth/context";
import { Confirm, ErrorNotice } from "../components/ui";
import { fmtTime } from "../components/format";

interface Preset {
  id: string;
  name: string;
  type: ChannelType;
  is_template: boolean;
  body: {
    config?: { video?: { codec?: string; width?: number; height?: number; bitrate_kbps?: number } };
    outputs?: unknown[];
  };
  version: number;
  updated_at: string;
}

interface PlanItem {
  type: string;
  name: string;
  action: string;
  messages: string[];
}

const ACTION_LABEL: Record<string, string> = {
  create: "Cria",
  skip: "Ignora",
  error: "Não importa",
  manual: "Refazer à mão",
};
const KIND_LABEL: Record<string, string> = { preset: "preset", channel: "canal", mux: "MPTS" };

function summary(p: Preset): string {
  const v = p.body.config?.video;
  const parts = [];
  if (v)
    parts.push(
      `${(v.codec ?? "").toUpperCase()} ${v.width}×${v.height}`,
      `${((v.bitrate_kbps ?? 0) / 1000).toFixed(1)} Mbit/s`,
    );
  parts.push(`${p.body.outputs?.length ?? 0} saída(s)`);
  return parts.join(", ");
}

export default function Presets() {
  const { can } = useAuth();
  const qc = useQueryClient();
  const nav = useNavigate();
  const q = useQuery({ queryKey: ["presets"], queryFn: () => get<{ items: Preset[] }>("presets") });
  const [removing, setRemoving] = useState<Preset | null>(null);
  const [renaming, setRenaming] = useState<{ p: Preset; name: string } | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const [importMsg, setImportMsg] = useState<string | null>(null);
  const file = useRef<HTMLInputElement>(null);
  const [plan, setPlan] = useState<{ name: string; body: unknown; items: PlanItem[] } | null>(null);
  const canWrite = can("preset.write");

  const exportAll = async () => {
    const data = await get<unknown>("config/export");
    const url = URL.createObjectURL(
      new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }),
    );
    const a = document.createElement("a");
    a.href = url;
    a.download = `morfeu-config-${new Date().toISOString().slice(0, 10)}.json`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const importFile = async (f: File) => {
    setErr(null);
    setImportMsg(null);
    try {
      const body = JSON.parse(await f.text());
      const dry = await api<{ items: PlanItem[] }>("POST", "config/import?dry_run=true", { body });
      setPlan({ name: f.name, body, items: dry.items });
    } catch (e) {
      setErr(e instanceof SyntaxError ? new Error("O arquivo não é um JSON válido.") : e);
    }
  };

  const applyImport = async () => {
    if (!plan) return;
    try {
      const r = await api<{ created: number }>("POST", "config/import", { body: plan.body });
      setImportMsg(`${plan.name}: ${r.created} item(ns) criado(s).`);
      setPlan(null);
      await qc.invalidateQueries();
    } catch (e) {
      setErr(e);
    }
  };

  const items = q.data?.items ?? [];
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Presets</h1>
          <p className="muted">
            Configurações prontas para criar canais iguais. Salve um canal como preset no detalhe
            dele.
          </p>
        </div>
        <div className="row">
          <button className="btn" onClick={() => void exportAll().catch(setErr)}>
            Exportar configuração
          </button>
          {can("system.configure") && (
            <>
              <button className="btn" onClick={() => file.current?.click()}>
                Importar configuração
              </button>
              <input
                ref={file}
                type="file"
                accept="application/json"
                hidden
                onChange={(e) => {
                  const f = e.target.files?.[0];
                  if (f) void importFile(f);
                  e.target.value = "";
                }}
              />
            </>
          )}
        </div>
      </div>
      <ErrorNotice error={err} />
      {importMsg && <div className="notice info">{importMsg}</div>}
      {plan && (
        <div className="block">
          <h3>Importar {plan.name}?</h3>
          <ul>
            {plan.items.map((i, n) => (
              <li key={n}>
                {ACTION_LABEL[i.action] ?? i.action}: {KIND_LABEL[i.type] ?? i.type} “{i.name}”
                {i.messages.length > 0 && <span className="muted"> — {i.messages.join("; ")}</span>}
              </li>
            ))}
          </ul>
          <div className="row">
            <button className="btn ghost" onClick={() => setPlan(null)}>
              Cancelar
            </button>
            <button
              className="btn primary"
              disabled={!plan.items.some((i) => i.action === "create")}
              onClick={() => void applyImport()}
            >
              Confirmar importação
            </button>
          </div>
        </div>
      )}
      {q.isSuccess && items.length === 0 && <p className="muted">Nenhum preset ainda.</p>}
      <table className="grid">
        <thead>
          <tr>
            <th>Nome</th>
            <th>Tipo</th>
            <th>Resumo</th>
            <th>Alterado</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {items.map((p) => (
            <tr key={p.id}>
              <td>
                {renaming?.p.id === p.id ? (
                  <input
                    aria-label="Novo nome"
                    autoFocus
                    value={renaming.name}
                    onChange={(e) => setRenaming({ p, name: e.target.value })}
                    onKeyDown={async (e) => {
                      if (e.key === "Escape") setRenaming(null);
                      if (e.key === "Enter") {
                        try {
                          await patch(`presets/${p.id}`, { name: renaming.name }, p.version);
                          setRenaming(null);
                          await qc.invalidateQueries({ queryKey: ["presets"] });
                        } catch (x) {
                          setErr(
                            x instanceof ApiError
                              ? new Error(x.errors[0]?.message ?? x.message)
                              : x,
                          );
                        }
                      }
                    }}
                  />
                ) : (
                  <strong>{p.name}</strong>
                )}
                {p.is_template && <span className="muted"> (modelo)</span>}
              </td>
              <td>{TYPE_LABEL[p.type]}</td>
              <td className="muted">{summary(p)}</td>
              <td className="num">{fmtTime(p.updated_at)}</td>
              <td className="row">
                {can("channel.write") && (
                  <button
                    className="btn"
                    onClick={() => nav(`/canais/novo?preset=${p.id}&tipo=${p.type}`)}
                  >
                    Criar canal
                  </button>
                )}
                {canWrite && !p.is_template && (
                  <>
                    <button className="btn ghost" onClick={() => setRenaming({ p, name: p.name })}>
                      Renomear
                    </button>
                    <button className="btn ghost" onClick={() => setRemoving(p)}>
                      Remover
                    </button>
                  </>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {removing && (
        <Confirm
          open
          onOpenChange={(v) => !v && setRemoving(null)}
          title={`Remover o preset ${removing.name}?`}
          actionLabel="Remover preset"
          danger
          onConfirm={async () => {
            await del(`presets/${removing.id}`, removing.version);
            await qc.invalidateQueries({ queryKey: ["presets"] });
            setRemoving(null);
          }}
        >
          Os canais criados a partir dele continuam como estão.
        </Confirm>
      )}
    </>
  );
}
