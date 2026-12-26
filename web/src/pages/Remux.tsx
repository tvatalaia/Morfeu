/**
 * Re-mux de BTS para retransmissora (ADR-009): recebe o BTS do mux da emissora e entrega o
 * sinal com a NIT do novo canal (canal físico, código de área, canal virtual, nomes) e, se
 * pedido, numa transmissão nova (modo, guarda e camadas), remontado com relógio próprio.
 */
import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, del, get, patch, post } from "../api/client";
import type { components } from "../api/schema";
import { useAuth } from "../auth/context";
import { Confirm, ErrorNotice, Field } from "../components/ui";
import {
  bodyFrom,
  channelMHz,
  describeLayer,
  draftFrom,
  fmt,
  num,
  s,
  savedPass,
  type Draft,
} from "./remuxForm";
import LayoutEditor, { LayerUseTable } from "./RemuxLayout";
import "./editor.css";

type Remux = components["schemas"]["Remux"];
type NitInfo = components["schemas"]["NitInfo"];

const STATE: Record<string, string> = {
  running: "No ar",
  restarting: "Reiniciando",
  stopped: "Parado",
};

const mhz = (hz?: number | null) =>
  hz == null ? "—" : `${(hz / 1e6).toLocaleString("pt-BR", { minimumFractionDigits: 6 })} MHz`;

function RemuxForm({ editing, onDone }: { editing?: Remux; onDone: () => void }) {
  const qc = useQueryClient();
  const [d, setD] = useState<Draft>(draftFrom(editing));
  const [err, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);
  const set = (p: Partial<Draft>) => setD({ ...d, ...p });
  const ch = num(d.channel);
  const freq = ch === undefined ? null : channelMHz(ch);
  const text = (
    k: keyof Draft,
    label: string,
    field: string,
    opts: { hint?: string; numeric?: boolean; placeholder?: string } = {},
  ) => (
    <Field label={label} hint={opts.hint} error={err?.fieldMessage(field)}>
      {(id, invalid) => (
        <input
          id={id}
          aria-invalid={invalid}
          inputMode={opts.numeric ? "numeric" : undefined}
          placeholder={opts.placeholder}
          value={d[k] as string}
          onChange={(e) => set({ [k]: e.target.value })}
        />
      )}
    </Field>
  );
  const submit = async () => {
    setErr(null);
    setOther(null);
    try {
      if (editing) await patch(`remuxes/${editing.id}`, bodyFrom(d, editing), editing.version);
      else await post("remuxes", bodyFrom(d));
      await qc.invalidateQueries({ queryKey: ["remuxes"] });
      onDone();
    } catch (e) {
      if (e instanceof ApiError && e.errors.length) setErr(e);
      else setOther(e);
    }
  };
  return (
    <div className="block">
      <h2>{editing ? `Editar ${editing.name}` : "Novo re-mux"}</h2>
      <div className="form-grid">{text("name", "Nome", "name")}</div>
      <fieldset className="block">
        <legend>Entrada: BTS do mux da emissora</legend>
        <div className="form-grid">
          {text("inAddress", "IP (multicast ou unicast)", "input")}
          {text("inPort", "Porta", "input.port", { numeric: true })}
          {text("inIface", "Interface de rede", "input.interface", {
            hint: "Vazio = a padrão. Ex.: eth1",
          })}
        </div>
      </fieldset>
      <fieldset className="block">
        <legend>Saída: BTS para a retransmissora</legend>
        <div className="mux-mode" role="radiogroup" aria-label="Como o sinal vai">
          <label className="check">
            <input
              type="radio"
              name="transport"
              checked={d.transport === "srt"}
              onChange={() => set({ transport: "srt" })}
            />
            SRT até o Morfeu Edge (recupera perdas do enlace)
          </label>
          <label className="check">
            <input
              type="radio"
              name="transport"
              checked={d.transport === "udp"}
              onChange={() => set({ transport: "udp" })}
            />
            UDP ou RTP direto (rede sem perdas)
          </label>
        </div>
        {d.transport === "udp" ? (
          <>
            <div className="form-grid">
              {text("outAddress", "IP de destino", "output")}
              {text("outPort", "Porta", "output.port", { numeric: true })}
              {text("outIface", "Interface de rede", "output.interface", {
                hint: "Vazio = a padrão.",
              })}
            </div>
            <label className="check">
              <input
                type="checkbox"
                checked={d.rtp}
                onChange={(e) => set({ rtp: e.target.checked })}
              />
              Enviar com cabeçalho RTP
            </label>
          </>
        ) : (
          <>
            <div className="form-grid">
              <Field label="Conexão" error={err?.fieldMessage("output_srt.mode")}>
                {(id) => (
                  <select
                    id={id}
                    value={d.srtMode}
                    onChange={(e) => set({ srtMode: e.target.value as Draft["srtMode"] })}
                  >
                    <option value="caller">A emissora chama a retransmissora</option>
                    <option value="listener">A retransmissora chama a emissora</option>
                  </select>
                )}
              </Field>
              {d.srtMode === "caller" &&
                text("srtAddress", "IP da retransmissora", "output_srt.address", {
                  hint: "IP do Morfeu Edge (pela VPN ou público).",
                })}
              {text("srtPort", "Porta SRT", "output_srt.port", { numeric: true })}
              {text("srtLatency", "Latência (ms)", "output_srt.latency_ms", {
                numeric: true,
                hint: "Internet: 1000 a 2000. Quanto maior, mais perda o SRT recupera.",
              })}
              <Field
                label="Senha (AES)"
                hint={
                  savedPass(editing) !== null
                    ? `Salva (final ${savedPass(editing)}). Vazio = mantém.`
                    : "De 10 a 79 caracteres; a mesma no Edge. Vazio = sem cifra."
                }
                error={err?.fieldMessage("output_srt.passphrase")}
              >
                {(id, invalid) => (
                  <input
                    id={id}
                    type="password"
                    autoComplete="new-password"
                    aria-invalid={invalid}
                    value={d.srtPass}
                    onChange={(e) => set({ srtPass: e.target.value })}
                  />
                )}
              </Field>
            </div>
            <div className="form-grid">
              {text("edgeUrl", "Status do Edge", "edge_status_url", {
                placeholder: "http://10.20.0.5:8090/status",
                hint: "O painel acompanha a retransmissora e abre alarme se ela parar.",
              })}
            </div>
          </>
        )}
      </fieldset>
      <fieldset className="block">
        <legend>Novo canal (vazio = como vem do mux)</legend>
        <div className="form-grid">
          <Field
            label="Canal físico"
            hint={
              freq == null
                ? "VHF 7 a 13 ou UHF 14 a 51."
                : `Frequência: ${freq.toLocaleString("pt-BR", { minimumFractionDigits: 6 })} MHz`
            }
            error={err?.fieldMessage("patch.channel")}
          >
            {(id, invalid) => (
              <input
                id={id}
                inputMode="numeric"
                aria-invalid={invalid}
                value={d.channel}
                onChange={(e) => set({ channel: e.target.value })}
              />
            )}
          </Field>
          {text("area", "Código de área", "patch.area_code", { numeric: true, hint: "0 a 4095." })}
          {text("rcKey", "Canal virtual", "patch.remote_control_key", {
            numeric: true,
            hint: "O número no controle remoto.",
          })}
          {text("tsName", "Nome do TS", "patch.ts_name", { hint: "Até 63 caracteres." })}
          {text("netName", "Nome da rede", "patch.network_name", { hint: "Até 64 caracteres." })}
        </div>
      </fieldset>
      <fieldset className="block">
        <legend>Transmissão</legend>
        <label className="check">
          <input
            type="checkbox"
            checked={d.rebuild}
            onChange={(e) => set({ rebuild: e.target.checked })}
          />
          Mudar modulação e camadas
        </label>
        {d.rebuild ? (
          <>
            <p className="muted">
              O sinal é remontado na transmissão nova, com IIP, PCR e relógio próprios. A NIT já sai
              com o modo, a guarda e a modulação novos.
            </p>
            <LayoutEditor
              value={d.layout}
              onChange={(layout) => set({ layout })}
              incoming={editing?.status.stats?.tmcc_in}
              inputLayers={editing?.status.stats?.input_layers}
              error={(f) => err?.fieldMessage(f)}
            />
          </>
        ) : (
          <p className="muted">
            Só a NIT muda. Camadas, modulação, serviços e o restante do sinal saem como chegam.
          </p>
        )}
      </fieldset>
      <ErrorNotice error={other} />
      {editing?.desired_state === "running" && (
        <p className="muted">Este re-mux está no ar: ao salvar, ele reinicia (cerca de 1 s).</p>
      )}
      <div className="row">
        <button className="btn ghost" onClick={onDone}>
          Cancelar
        </button>
        <button className="btn primary" onClick={() => void submit()}>
          {editing ? "Salvar" : "Criar re-mux"}
        </button>
      </div>
    </div>
  );
}

type SrtLinkStats = components["schemas"]["SrtLinkStats"];
type EdgeView = components["schemas"]["EdgeView"];

/** O enlace até a retransmissora: SRT visto da emissora e o Morfeu Edge. */
function Link({ srt, edge }: { srt?: SrtLinkStats; edge?: EdgeView | null }) {
  const e = edge?.stats;
  return (
    <div className="table-scroll">
      <table className="grid">
        <thead>
          <tr>
            <th>Enlace</th>
            <th>Estado</th>
            <th>Perdidos</th>
            <th>Recuperados</th>
            <th>Não recuperados</th>
          </tr>
        </thead>
        <tbody>
          {srt && (
            <tr>
              <td>SRT (emissora)</td>
              <td className={srt.connected ? undefined : "error"}>
                {srt.connected
                  ? `Conectado · ${fmt(srt.rate_mbps)} Mb/s · RTT ${fmt(srt.rtt_ms)} ms`
                  : "Sem conexão"}
              </td>
              <td>
                {srt.lost}
                {srt.loss_pct ? ` (${fmt(srt.loss_pct)}%)` : ""}
              </td>
              <td>{srt.retransmitted}</td>
              <td className={srt.dropped ? "error" : undefined}>{srt.dropped}</td>
            </tr>
          )}
          {edge && (
            <tr>
              <td>Retransmissora{e?.name ? ` (${e.name})` : ""}</td>
              <td className={edge.reachable && e?.receiving ? undefined : "error"}>
                {!edge.reachable
                  ? `Edge ${edge.error ?? "sem resposta"}`
                  : e?.receiving
                    ? `Entregando ${fmt(e.out_mbps)} Mb/s ao transmissor`
                    : "Edge sem sinal"}
              </td>
              <td>{e ? e.srt.lost : "—"}</td>
              <td>{e ? e.srt.retransmitted : "—"}</td>
              <td className={e?.tsp_gaps ? "error" : undefined}>
                {e ? `${e.tsp_gaps} pacotes` : "—"}
              </td>
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

function FromTo({ a, b }: { a?: NitInfo; b?: NitInfo }) {
  const rows: [string, (x?: NitInfo) => string][] = [
    ["Canal físico", (x) => s(x?.channel) || "—"],
    ["Frequência", (x) => mhz(x?.frequency_hz)],
    ["Código de área", (x) => s(x?.area_code) || "—"],
    ["Canal virtual", (x) => s(x?.remote_control_key) || "—"],
    ["Nome do TS", (x) => x?.ts_name ?? "—"],
    ["Nome da rede", (x) => x?.network_name ?? "—"],
  ];
  return (
    <div className="table-scroll">
      <table className="grid">
        <thead>
          <tr>
            <th>NIT</th>
            <th>Do mux</th>
            <th>Para a retransmissora</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(([label, f]) => (
            <tr key={label} className={f(a) !== f(b) ? undefined : "off"}>
              <td>{label}</td>
              <td>{f(a)}</td>
              <td>
                <strong>{f(b)}</strong>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export default function RemuxPage() {
  const { can } = useAuth();
  const qc = useQueryClient();
  const q = useQuery({
    queryKey: ["remuxes"],
    queryFn: () => get<{ items: Remux[] }>("remuxes"),
    refetchInterval: 3_000,
  });
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Remux | null>(null);
  const [removing, setRemoving] = useState<Remux | null>(null);
  const [stopping, setStopping] = useState<Remux | null>(null);
  const [err, setErr] = useState<unknown>(null);
  const canWrite = can("preset.write");
  const busy = creating || editing !== null;
  const act = async (r: Remux, a: "start" | "stop") => {
    setErr(null);
    try {
      await post(`remuxes/${r.id}/actions/${a}`);
      await qc.invalidateQueries({ queryKey: ["remuxes"] });
    } catch (e) {
      setErr(e);
    }
  };
  const items = q.data?.items ?? [];
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Re-mux BTS</h1>
          <p className="muted">
            O sinal do mux da emissora com a NIT do novo canal, para uma retransmissora.
          </p>
        </div>
        {canWrite && !busy && (
          <button className="btn primary" onClick={() => setCreating(true)}>
            Novo re-mux
          </button>
        )}
      </div>
      {creating && <RemuxForm onDone={() => setCreating(false)} />}
      {editing && <RemuxForm key={editing.id} editing={editing} onDone={() => setEditing(null)} />}
      <ErrorNotice error={err} />
      {q.isSuccess && items.length === 0 && !creating && (
        <p className="muted">Nenhum re-mux configurado.</p>
      )}
      {!editing &&
        items.map((r) => {
          const st = r.status.stats;
          return (
            <section key={r.id} className="block">
              <div className="page-head">
                <div>
                  <h2>{r.name}</h2>
                  <p className="muted">
                    {STATE[r.status.state]} · {r.input.address}:{r.input.port} →{" "}
                    {r.output_srt
                      ? r.output_srt.mode === "caller"
                        ? `SRT ${r.output_srt.address}:${r.output_srt.port}`
                        : `SRT escutando na porta ${r.output_srt.port}`
                      : `${r.output.address}:${r.output.port}${r.output_rtp ? " (RTP)" : ""}`}
                    {st ? ` · entrada ${st.in_mbps} Mb/s · saída ${st.out_mbps} Mb/s` : ""}
                  </p>
                  {r.status.state !== "stopped" && st && !st.receiving && (
                    <p className="error">Sem sinal na entrada.</p>
                  )}
                  {st?.not_bts && (
                    <p className="error">
                      Chega TS comum (188 bytes), não BTS: confira a saída do mux.
                    </p>
                  )}
                  {r.status.last_error && (
                    <p className="error">Último erro: {r.status.last_error}</p>
                  )}
                </div>
                <div className="row">
                  {can("channel.start_stop") &&
                    (r.status.state === "stopped" ? (
                      <button className="btn primary" onClick={() => void act(r, "start")}>
                        Iniciar
                      </button>
                    ) : (
                      <button className="btn danger" onClick={() => setStopping(r)}>
                        Parar
                      </button>
                    ))}
                  {canWrite && !busy && (
                    <button className="btn ghost" onClick={() => setEditing(r)}>
                      Editar
                    </button>
                  )}
                  {canWrite && (
                    <button className="btn ghost" onClick={() => setRemoving(r)}>
                      Remover
                    </button>
                  )}
                </div>
              </div>
              {st?.nit_in ? (
                <FromTo a={st.nit_in} b={st.nit_out} />
              ) : (
                <p className="muted">
                  Pedido: canal {r.patch.channel ?? "como vem"}
                  {r.frequency_hz ? ` (${mhz(r.frequency_hz)})` : ""}
                  {r.patch.area_code != null ? ` · área ${r.patch.area_code}` : ""}. O de/para
                  aparece quando a NIT do mux chegar.
                </p>
              )}
              {(st?.srt || r.edge) && <Link srt={st?.srt} edge={r.edge} />}
              {r.layout && st?.rebuilt && st.layers && (
                <LayerUseTable layout={r.layout} layers={st.layers} />
              )}
              {r.layout && !st?.rebuilt && (
                <p className="muted">
                  Transmissão nova: modo {r.layout.mode}, guarda {r.layout.guard} ·{" "}
                  {r.layout.layers.map(describeLayer).join(" / ")}
                </p>
              )}
              {st?.tmcc_in && (
                <p className="muted small">
                  Chega: modo {st.tmcc_in.mode}, guarda {st.tmcc_in.guard} ·{" "}
                  {st.tmcc_in.layers.map(describeLayer).join(" / ")}
                </p>
              )}
              {st && (
                <p className="muted small">
                  {st.packets.toLocaleString("pt-BR")} pacotes · {st.nit_sections} NIT reescritas
                  {st.parity == null ? "" : st.parity ? " · paridade RS" : " · sem paridade"}
                  {st.nit_dropped ? ` · ${st.nit_dropped} NIT não couberam` : ""}
                </p>
              )}
            </section>
          );
        })}
      {stopping && (
        <Confirm
          open
          onOpenChange={(v) => !v && setStopping(null)}
          title={`Parar ${stopping.name}?`}
          actionLabel="Parar re-mux"
          danger
          onConfirm={async () => {
            await act(stopping, "stop");
            setStopping(null);
          }}
        >
          A retransmissora deixa de receber o sinal.
        </Confirm>
      )}
      {removing && (
        <Confirm
          open
          onOpenChange={(v) => !v && setRemoving(null)}
          title={`Remover ${removing.name}?`}
          actionLabel="Remover re-mux"
          danger
          onConfirm={async () => {
            await del(`remuxes/${removing.id}`, removing.version);
            await qc.invalidateQueries({ queryKey: ["remuxes"] });
            setRemoving(null);
          }}
        >
          O re-mux sai do ar e a configuração é removida.
        </Confirm>
      )}
    </>
  );
}
