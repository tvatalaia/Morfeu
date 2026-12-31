/**
 * Editor de canal (US-2.1 a US-2.4, US-3.1, US-5.1, US-8.1): entrada, vídeo, áudio, TS,
 * SCTE, legenda e saídas. Os erros que a API devolve aparecem no campo certo
 * (`video.bitrate_kbps`, `outputs[1].srt.port`…). Canal novo pode partir de um preset.
 */
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import * as Tabs from "@radix-ui/react-tabs";
import { ApiError, del, get, patch, post } from "../api/client";
import type { Channel } from "../api/types";
import { ErrorNotice, Field } from "../components/ui";
import { DEFAULT_CHANNEL, getPath, planOutputs, setPath, type Json } from "./channelForm";
import { useNetwork } from "../api/network";
import { channelFromService, type Backup } from "./muxTable";
import OneSegEditor from "./OneSegEditor";
import "./editor.css";

const NEW_OUTPUT: Record<string, Json> = {
  udp: { name: "UDP", kind: "udp", udp: { address: "239.1.1.1", port: 5000 } },
  rtp: { name: "RTP", kind: "rtp", udp: { address: "239.1.1.2", port: 5004 } },
  srt: {
    name: "SRT",
    kind: "srt",
    srt: { mode: "caller", address: "", port: 9000, latency_ms: 500 },
  },
  hls: {
    name: "HLS",
    kind: "hls",
    hls: {
      segment_s: 4,
      playlist_size: 6,
      renditions: [{ width: 1280, height: 720, bitrate_kbps: 3500 }],
    },
  },
  sdi: { name: "SDI", kind: "sdi", sdi: { sdi_port_id: "decklink:0:1", format: "1080i59.94" } },
};

/** Campo do editor ligado a um caminho do canal; o erro vem da API pelo mesmo caminho. */
function Bound({
  c,
  set,
  err,
  path,
  apiPath,
  label,
  hint,
  type = "text",
  options,
  fallback,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  err: ApiError | null;
  path: string;
  apiPath?: string;
  label: string;
  hint?: string;
  type?: "text" | "number" | "select" | "password";
  options?: [string, string][];
  /** Valor mostrado quando o canal ainda não tem o campo (canal antigo). */
  fallback?: string;
}) {
  const v = getPath(c, path) ?? fallback;
  const msg = err?.fieldMessage(apiPath ?? path.replace(/^config\./, ""));
  return (
    <Field label={label} hint={hint} error={msg}>
      {(id, invalid, describedBy) =>
        type === "select" ? (
          <select
            id={id}
            aria-invalid={invalid}
            aria-describedby={describedBy}
            value={String(v ?? "")}
            onChange={(e) => set(path, e.target.value)}
          >
            {/* valor que não está na lista (porta que não serve, por exemplo): aparece
                como está, para a pessoa ver e escolher outra, em vez de a lista mostrar a
                primeira opção enquanto o formulário guarda outra */}
            {!options!.some(([val]) => val === String(v ?? "")) && (
              <option value={String(v ?? "")} disabled>
                {v ? `${String(v)} (não disponível aqui)` : "Escolha…"}
              </option>
            )}
            {options!.map(([val, txt]) => (
              <option key={val} value={val}>
                {txt}
              </option>
            ))}
          </select>
        ) : (
          <input
            id={id}
            type={type}
            aria-invalid={invalid}
            aria-describedby={describedBy}
            value={v === undefined || v === null ? "" : String(v)}
            onChange={(e) =>
              set(
                path,
                type === "number"
                  ? e.target.value === ""
                    ? undefined
                    : Number(e.target.value)
                  : e.target.value,
              )
            }
          />
        )
      }
    </Field>
  );
}

function Check({
  c,
  set,
  path,
  label,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  path: string;
  label: string;
}) {
  return (
    <label className="check">
      <input
        type="checkbox"
        checked={Boolean(getPath(c, path))}
        onChange={(e) => set(path, e.target.checked)}
      />
      {label}
    </label>
  );
}

/** Segredo: mostra se está gravado; digitar substitui. */
function SecretInput({
  c,
  set,
  err,
  path,
  label,
  hint,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  err: ApiError | null;
  path: string;
  label: string;
  hint?: string;
}) {
  const v = getPath(c, path) as { set?: boolean; last4?: string; value?: string } | undefined;
  const stored = v?.set ? `gravada, termina em ${v.last4}` : "não definida";
  return (
    <Field
      label={label}
      hint={hint ?? `Atual: ${stored}. Digite para trocar.`}
      error={err?.fieldMessage(path)}
    >
      {(id, invalid, describedBy) => (
        <input
          id={id}
          type="password"
          autoComplete="new-password"
          aria-invalid={invalid}
          aria-describedby={describedBy}
          value={v?.value ?? ""}
          onChange={(e) =>
            set(
              path,
              e.target.value
                ? { value: e.target.value }
                : v?.set
                  ? { set: true, last4: v.last4 }
                  : undefined,
            )
          }
        />
      )}
    </Field>
  );
}

const FPS: [string, string][] = [
  ["30000/1001", "29,97"],
  ["60000/1001", "59,94"],
  ["25", "25"],
  ["50", "50"],
  ["30", "30"],
  ["60", "60"],
];

/** Preenche o canal pelo backup do mux da emissora (Lote G): escolhe o serviço e aplica. */
function ImportFromMux({ c, onApply }: { c: Json; onApply: (c: Json) => void }) {
  const file = useRef<HTMLInputElement>(null);
  const [backup, setBackup] = useState<Backup | null>(null);
  const [notes, setNotes] = useState<string[]>([]);
  const [fail, setFail] = useState<unknown>(null);
  const onFile = async (f: File | undefined) => {
    setFail(null);
    setNotes([]);
    if (!f) return;
    try {
      setBackup(await post<Backup>("muxes/import-backup", { xml: await f.text() }));
    } catch (e) {
      setFail(e);
    } finally {
      if (file.current) file.current.value = "";
    }
  };
  return (
    <div className="block">
      <div className="row">
        <input
          ref={file}
          type="file"
          accept=".xml,text/xml,application/xml"
          hidden
          aria-label="Arquivo de backup do mux"
          onChange={(e) => void onFile(e.target.files?.[0])}
        />
        <button type="button" className="btn ghost" onClick={() => file.current?.click()}>
          Importar da tabela do mux
        </button>
        <span className="muted small">
          Backup (XML) do mux Hitachi: preenche PIDs, tags e Service ID.
        </span>
      </div>
      <ErrorNotice error={fail} />
      {backup && (
        <Field label="Serviço da tabela">
          {(id) => (
            <select
              id={id}
              defaultValue=""
              onChange={(e) => {
                const s = backup.services[Number(e.target.value)];
                if (!s) return;
                const r = channelFromService(c, s, setPath);
                setNotes(r.notes);
                onApply(r.channel as Json);
              }}
            >
              <option value="" disabled>
                Escolha ({backup.network_name})
              </option>
              {backup.services.map((s, k) => (
                <option key={s.service_id} value={k}>
                  {s.name} ({s.service_id})
                </option>
              ))}
            </select>
          )}
        </Field>
      )}
      {notes.length > 0 && (
        <ul className="mux-notes" role="status">
          {notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** No canal novo de encoder, troca a porta de entrada que não recebe sinal pela primeira
 * que recebe (Mini Recorder no lugar de uma Mini Monitor). */
function withInputPort(
  c: Json | null,
  editing: boolean,
  ports: { id: string; present: boolean; input?: boolean }[] | undefined,
): Json | null {
  if (editing || !c || !ports || c.type !== "encoder" || getPath(c, "input.kind") !== "sdi")
    return c;
  const cur = String(getPath(c, "input.sdi_port_id") ?? "");
  if (ports.some((p) => p.id === cur && p.input !== false)) return c;
  const first = ports.find((p) => p.input !== false && p.present)?.id;
  return first ? setPath(c, "input.sdi_port_id", first) : c;
}

export default function ChannelEditor() {
  const { id } = useParams();
  const editing = Boolean(id);
  const nav = useNavigate();
  const qc = useQueryClient();
  const existing = useQuery({
    queryKey: ["channel", id],
    queryFn: () => get<Channel>(`channels/${id}`),
    enabled: editing,
  });
  const hw = useQuery({
    queryKey: ["hardware"],
    queryFn: () =>
      get<{
        sdi_ports: {
          id: string;
          model: string;
          used_by: string | null;
          present: boolean;
          input?: boolean;
          output?: boolean;
        }[];
      }>("system/hardware"),
  });
  const presets = useQuery({
    queryKey: ["presets"],
    queryFn: () =>
      get<{ items: { id: string; name: string; type: string; is_template: boolean }[] }>("presets"),
    enabled: !editing,
  });
  const [search] = useSearchParams();
  const [draft, setDraft] = useState<Json | null>(() => {
    const t = search.get("tipo");
    return !editing && t && t !== "encoder"
      ? {
          ...DEFAULT_CHANNEL,
          type: t,
          input: { kind: "srt", srt: { mode: "listener", port: 9000, latency_ms: 800 } },
        }
      : null;
  });
  const [presetId, setPresetId] = useState(search.get("preset") ?? "");
  const [saveErr, setErr] = useState<ApiError | null>(null);
  const [other, setOther] = useState<unknown>(null);
  const [saving, setSaving] = useState(false);

  const base: Json | null = useMemo(() => {
    if (!editing) return DEFAULT_CHANNEL;
    if (!existing.data) return null;
    const { name, type, protected: p, autostart, input, config, outputs } = existing.data;
    return { name, type, protected: p, autostart, input, config, outputs };
  }, [editing, existing.data]);
  // canal novo: a porta padrão (decklink:0:0) pode ser uma placa só de saída (Mini
  // Monitor); vale a primeira porta que recebe sinal (calculado, sem estado extra: a
  // próxima edição já leva a porta certa para o rascunho)
  const c = withInputPort(draft ?? base, editing, hw.data?.sdi_ports);
  // valida enquanto a pessoa digita, com as mesmas regras do servidor (US-2.1)
  const liveErr = useLiveValidation(draft === null ? null : c, editing ? id : undefined, !presetId);
  const err = saveErr ?? liveErr;
  if (!c) return <p className="muted">Carregando…</p>;
  const set = (p: string, v: unknown) => {
    setErr(null);
    setDraft(setPath(c, p, v));
  };

  // Mini Recorder só recebe e Mini Monitor só gera: cada lista mostra só as que servem
  const portList = (dir: "input" | "output"): [string, string][] =>
    (hw.data?.sdi_ports ?? [])
      .filter((p) => p[dir] !== false)
      .map((p) => [
        p.id,
        `${p.id} · ${p.model}${p.used_by ? ` (usada por ${p.used_by})` : ""}${p.present ? "" : " — ausente"}`,
      ]);
  const ports = portList("input");
  const outPorts = portList("output");
  const ipInput = c.type !== "encoder";
  const inputKind = String(getPath(c, "input.kind"));
  const outputs = (c.outputs as Json[]) ?? [];

  const save = async () => {
    setSaving(true);
    setErr(null);
    setOther(null);
    try {
      if (editing && existing.data) {
        const { name, protected: p, autostart, input, config, outputs: o } = c;
        if (existing.data.status.state === "stopped") {
          await patch(
            `channels/${id}`,
            { name, protected: p, autostart, input, config, outputs: o },
            existing.data.version,
          );
        } else {
          // no ar: cada saída vai a quente pelo worker; o resto fica para "Aplicar"
          const version = async () => (await get<Channel>(`channels/${id}`)).version;
          const plan = planOutputs(existing.data.outputs as unknown as Json[], (o as Json[]) ?? []);
          for (const oid of plan.remove)
            await del(`channels/${id}/outputs/${oid}`, await version());
          for (const u of plan.update)
            await patch(`channels/${id}/outputs/${u.id}`, u.body, await version());
          for (const body of plan.add) await post(`channels/${id}/outputs`, body);
          const before = existing.data;
          const rest = { name, protected: p, autostart, input, config };
          const changed = (Object.keys(rest) as (keyof typeof rest)[]).some(
            (k) => JSON.stringify(rest[k]) !== JSON.stringify(before[k]),
          );
          if (changed) await patch(`channels/${id}`, rest, await version());
        }
        await qc.invalidateQueries({ queryKey: ["channel", id] });
        nav(`/canais/${id}`);
      } else {
        const body = presetId
          ? { preset_id: presetId, name: c.name, input: c.input, outputs: c.outputs }
          : c;
        const r = await post<{ id: string }>("channels", body);
        await qc.invalidateQueries({ queryKey: ["channels"] });
        nav(`/canais/${r.id}`);
      }
    } catch (e) {
      if (e instanceof ApiError && e.errors.length > 0) setErr(e);
      else setOther(e);
    } finally {
      setSaving(false);
    }
  };

  const tab = (value: string, label: string, body: ReactNode) => ({ value, label, body });
  const tabs = [
    tab(
      "geral",
      "Geral e entrada",
      <>
        <div className="form-grid">
          <Bound c={c} set={set} err={err} path="name" label="Nome do canal" />
          <Field label="Tipo">
            {(fid) => (
              <select
                id={fid}
                value={String(c.type)}
                disabled={editing}
                onChange={(e) => {
                  const t = e.target.value;
                  setDraft(
                    setPath(
                      setPath(c, "type", t),
                      "input",
                      t === "encoder"
                        ? { kind: "sdi", sdi_port_id: ports[0]?.[0] ?? "decklink:0:0" }
                        : { kind: "srt", srt: { mode: "listener", port: 9000, latency_ms: 800 } },
                    ),
                  );
                }}
              >
                <option value="encoder">Encoder (SDI → rede)</option>
                <option value="decoder">Decoder (rede → SDI)</option>
                <option value="transcoder">Transcoder (rede → rede)</option>
              </select>
            )}
          </Field>
          {!editing && (
            <Field
              label="A partir de um preset (opcional)"
              hint="O preset traz codificação, áudio, TS e saídas."
            >
              {(fid) => (
                <select id={fid} value={presetId} onChange={(e) => setPresetId(e.target.value)}>
                  <option value="">Sem preset</option>
                  {(presets.data?.items ?? [])
                    .filter((p) => p.type === c.type)
                    .map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name}
                        {p.is_template ? " (modelo)" : ""}
                      </option>
                    ))}
                </select>
              )}
            </Field>
          )}
        </div>
        <Check
          c={c}
          set={set}
          path="protected"
          label="Canal protegido (parar exige permissão especial)"
        />
        <Check
          c={c}
          set={set}
          path="autostart"
          label="Volta ao ar sozinho quando o servidor reinicia"
        />
        <h3>Entrada</h3>
        {!ipInput ? (
          <div className="form-grid">
            <Bound
              c={c}
              set={set}
              err={err}
              path="input.sdi_port_id"
              label="Porta SDI"
              type="select"
              options={ports.length ? ports : [["decklink:0:0", "decklink:0:0"]]}
            />
          </div>
        ) : (
          <>
            <div className="form-grid">
              <Field label="Recepção">
                {(fid) => (
                  <select
                    id={fid}
                    value={inputKind}
                    onChange={(e) => {
                      const k = e.target.value;
                      set(
                        "input",
                        k === "srt"
                          ? { kind: "srt", srt: { mode: "listener", port: 9000, latency_ms: 800 } }
                          : { kind: k, udp: { address: "239.1.1.1", port: 5000 } },
                      );
                    }}
                  >
                    <option value="srt">SRT</option>
                    <option value="udp">UDP</option>
                    <option value="rtp">RTP</option>
                  </select>
                )}
              </Field>
            </div>
            {inputKind === "srt" ? (
              <SrtFields c={c} set={set} err={err} base="input.srt" />
            ) : (
              <UdpFields c={c} set={set} err={err} base="input.udp" />
            )}
            <Bound
              c={c}
              set={set}
              err={err}
              path="input.service_id"
              type="number"
              label="Serviço (num MPTS)"
              hint="Deixe vazio para o primeiro programa."
            />
          </>
        )}
      </>,
    ),
    tab(
      "video",
      "Vídeo",
      presetId ? (
        <p className="muted">A codificação vem do preset escolhido.</p>
      ) : (
        <div className="form-grid">
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.codec"
            label="Codec"
            type="select"
            options={[
              ["h264", "H.264"],
              ["hevc", "H.265 (HEVC)"],
            ]}
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.profile"
            label="Perfil"
            type="select"
            options={[
              ["high", "High"],
              ["main", "Main"],
              ["main10", "Main 10"],
              ["high422", "High 4:2:2"],
            ]}
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.width"
            label="Largura"
            type="number"
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.height"
            label="Altura"
            type="number"
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.scan"
            label="Varredura"
            type="select"
            options={[
              ["interlaced", "Entrelaçada"],
              ["progressive", "Progressiva"],
            ]}
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.fps"
            label="Quadros por segundo"
            type="select"
            options={FPS}
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.bitrate_kbps"
            label="Taxa (kbit/s)"
            type="number"
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.gop_frames"
            label="GOP (quadros)"
            type="number"
          />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.video.cpu_usage"
            label="Uso do processador (sem GPU)"
            type="select"
            options={[
              ["normal", "Normal (melhor imagem)"],
              ["economico", "Economia (20% a 40% menos)"],
              ["minimo", "Mínimo (cerca de 60% menos)"],
            ]}
            hint="Vale quando o canal codifica no processador. Na GPU (NVENC) não muda nada. Reinicie o canal para aplicar."
          />
          {c.type === "transcoder" && (
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.video.deinterlace"
              label="Desentrelaçamento da entrada"
              type="select"
              options={[
                ["adaptive", "Adaptativo"],
                ["none", "Nenhum"],
              ]}
            />
          )}
        </div>
      ),
    ),
    tab(
      "audio",
      "Áudio",
      presetId ? (
        <p className="muted">O áudio vem do preset escolhido.</p>
      ) : (
        <>
          {((getPath(c, "config.audio") as Json[]) ?? []).map((_, i) => (
            <fieldset key={i} className="block">
              <legend>Faixa {i + 1}</legend>
              <div className="form-grid">
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`config.audio[${i}].codec`}
                  label="Codec"
                  type="select"
                  options={[
                    ["aac_lc", "AAC-LC"],
                    ["he_aac_v1", "HE-AAC v1"],
                    ["he_aac_v2", "HE-AAC v2"],
                    ["mp2", "MPEG-1 Layer II"],
                    ["ac3", "AC-3"],
                    ["passthrough", "Dolby (passagem)"],
                  ]}
                />
                <Field
                  label="Pares SDI"
                  hint="Ex.: 1 ou 1,2 (cada par é estéreo)"
                  error={err?.fieldMessage(`audio[${i}].pairs`)}
                >
                  {(fid) => (
                    <input
                      id={fid}
                      value={((getPath(c, `config.audio[${i}].pairs`) as number[]) ?? []).join(",")}
                      onChange={(e) =>
                        set(
                          `config.audio[${i}].pairs`,
                          e.target.value
                            .split(",")
                            .map((x) => Number(x.trim()))
                            .filter((n) => n > 0),
                        )
                      }
                    />
                  )}
                </Field>
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`config.audio[${i}].bitrate_kbps`}
                  label="Taxa (kbit/s)"
                  type="number"
                />
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`config.audio[${i}].lang`}
                  label="Idioma (ISO 639)"
                />
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`config.audio[${i}].pid`}
                  label="PID"
                  type="number"
                />
                {Boolean(getPath(c, "config.ts.isdb_tb")) && (
                  <Bound
                    c={c}
                    set={set}
                    err={err}
                    path={`config.audio[${i}].component_tag`}
                    label="Component tag"
                    type="number"
                    hint="Como na tabela do mux (ex.: 16 = 0x10)."
                  />
                )}
              </div>
              <button
                className="btn ghost"
                onClick={() =>
                  set(
                    "config.audio",
                    ((getPath(c, "config.audio") as Json[]) ?? []).filter((__, j) => j !== i),
                  )
                }
              >
                Remover faixa
              </button>
            </fieldset>
          ))}
          <button
            className="btn"
            onClick={() => {
              const a = (getPath(c, "config.audio") as Json[]) ?? [];
              set("config.audio", [
                ...a,
                {
                  pairs: [a.length + 1],
                  codec: "aac_lc",
                  bitrate_kbps: 128,
                  lang: "por",
                  pid: 258 + a.length,
                },
              ]);
            }}
          >
            Adicionar faixa
          </button>
        </>
      ),
    ),
    tab(
      "ts",
      "TS, SCTE e legenda",
      presetId ? (
        <p className="muted">TS, SCTE e legenda vêm do preset escolhido.</p>
      ) : (
        <>
          <div className="form-grid">
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.service_id"
              label="Service ID"
              type="number"
            />
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.service_name"
              label="Nome do serviço"
            />
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.pmt_pid"
              label="PID da PMT"
              type="number"
            />
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.video_pid"
              label="PID do vídeo"
              type="number"
            />
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.pcr_pid"
              label="PID do PCR"
              type="number"
              hint={
                getPath(c, "config.ts.isdb_tb")
                  ? "O da tabela do mux (pode ser um PID só de PCR)."
                  : "Use o mesmo do vídeo."
              }
            />
            {Boolean(getPath(c, "config.ts.isdb_tb")) && (
              <>
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path="config.ts.video_component_tag"
                  label="Component tag do vídeo"
                  type="number"
                  hint="Como na tabela do mux (ex.: 0)."
                />
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path="config.ts.caption_pid"
                  label="PID da legenda ABNT"
                  type="number"
                  hint="278 no HD, 530 no 1SEG. Vazio = sem legenda."
                />
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path="config.ts.caption_component_tag"
                  label="Component tag da legenda"
                  type="number"
                  hint="48 (0x30) no HD, 135 (0x87) no 1SEG."
                />
              </>
            )}
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.mux_rate_kbps"
              label="Taxa do TS (kbit/s)"
              type="number"
            />
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.ts.scte35_pid"
              label="PID do SCTE-35"
              type="number"
              hint="Vazio = sem SCTE-35."
            />
          </div>
          <Check c={c} set={set} path="config.ts.isdb_tb" label="Perfil ISDB-Tb (mux Hitachi)" />
          <ImportFromMux
            c={c}
            onApply={(next) => {
              setErr(null);
              setDraft(next);
            }}
          />
          <p className="muted small">
            Para alimentar o mux da emissora: áudio AAC em LATM, PCR e component tags como na tabela
            do mux. Os PIDs e o Service ID têm de ser os da tabela. A legenda ABNT é gerada do
            closed caption que chega na entrada (ligue o repasse abaixo).
          </p>
          <Check c={c} set={set} path="config.scte.manual" label="Breaks pela API e pelo painel" />
          <Check
            c={c}
            set={set}
            path="config.scte.from_scte104"
            label="SCTE-104 do playout (SDI)"
          />
          <Check
            c={c}
            set={set}
            path="config.scte.auto_return"
            label="Volta automática ao fim do break"
          />
          <Check
            c={c}
            set={set}
            path="config.captions.passthrough_608_708"
            label="Repassar closed caption 608/708"
          />
          <Check c={c} set={set} path="config.captions.webvtt" label="Legendas WebVTT no HLS" />
          <Bound
            c={c}
            set={set}
            err={err}
            path="config.captions.auto"
            label="Legenda automática (reconhecimento de fala)"
            type="select"
            fallback="off"
            options={[
              ["off", "Desligada"],
              ["when_missing", "Só quando o sinal chegar sem legenda"],
              ["always", "Sempre (troca a legenda do sinal)"],
            ]}
            hint="Gera a legenda pelo áudio da faixa 1, no próprio servidor. Precisa do Calíope instalado (sudo morfeuctl legenda instalar). Reinicie o canal para aplicar."
          />
          <label className="check">
            <input
              type="checkbox"
              checked={Number(getPath(c, "config.captions.absence_alarm_s") ?? 0) === 0}
              onChange={(e) => set("config.captions.absence_alarm_s", e.target.checked ? 0 : 30)}
            />
            Este sinal não tem legenda (não alarmar legenda ausente)
          </label>
          {Number(getPath(c, "config.captions.absence_alarm_s") ?? 0) > 0 && (
            <Bound
              c={c}
              set={set}
              err={err}
              path="config.captions.absence_alarm_s"
              label="Alarme de legenda ausente após (s)"
              type="number"
              hint="Com o canal no ar, esta opção e o tempo valem na hora, sem reiniciar."
            />
          )}
        </>
      ),
    ),
    ...(c.type === "decoder"
      ? []
      : [
          tab(
            "oneseg",
            "1seg (PIP)",
            presetId ? (
              <p className="muted">O 1seg vem do preset escolhido.</p>
            ) : (
              <OneSegEditor c={c} set={set} err={err} />
            ),
          ),
        ]),
    tab(
      "saidas",
      `Saídas (${outputs.length})`,
      <OutputsEditor c={c} set={set} err={err} ports={outPorts} />,
    ),
  ];

  const errorsIn = (label: string) =>
    err ? err.errors.filter((e) => label.startsWith(tabOf(e.field))).length : 0;

  return (
    <>
      <div className="page-head">
        <h1>{editing ? `Editar ${existing.data?.name ?? ""}` : "Novo canal"}</h1>
        <div className="row">
          <button className="btn ghost" onClick={() => nav(-1)}>
            Cancelar
          </button>
          <button
            className="btn primary"
            disabled={saving || liveErr !== null}
            title={liveErr ? "Corrija os campos marcados para salvar" : undefined}
            onClick={() => void save()}
          >
            {editing ? "Salvar alterações" : "Criar canal"}
          </button>
        </div>
      </div>
      {editing && existing.data?.status.state === "on_air" && (
        <div className="notice info">
          O canal está no ar. Saídas novas ou alteradas entram a quente; mudanças de codificação
          ficam gravadas e você aplica depois, no detalhe do canal.
        </div>
      )}
      {err && (
        <div className="notice error" role="alert">
          Corrija os campos marcados:{" "}
          {err.errors.length === 1 ? "1 problema" : `${err.errors.length} problemas`} (
          {[...new Set(err.errors.map((e) => tabOf(e.field)))].join(", ")}).
        </div>
      )}
      <ErrorNotice error={other} />
      <Tabs.Root defaultValue="geral">
        <Tabs.List className="tabs-list" aria-label="Partes do canal">
          {tabs.map((t) => (
            <Tabs.Trigger key={t.value} value={t.value}>
              {t.label}
              {errorsIn(t.label) > 0 && (
                <span className="tab-err">
                  {" "}
                  ({errorsIn(t.label) === 1 ? "1 erro" : `${errorsIn(t.label)} erros`})
                </span>
              )}
            </Tabs.Trigger>
          ))}
        </Tabs.List>
        {tabs.map((t) => (
          <Tabs.Content key={t.value} value={t.value} className="section">
            {t.body}
          </Tabs.Content>
        ))}
      </Tabs.Root>
    </>
  );
}

function tabOf(field: string): string {
  if (field.startsWith("video")) return "Vídeo";
  if (field.startsWith("audio")) return "Áudio";
  if (field.startsWith("ts") || field.startsWith("captions") || field.startsWith("scte"))
    return "TS, SCTE e legenda";
  if (field.startsWith("oneseg")) return "1seg (PIP)";
  if (field.startsWith("outputs")) return "Saídas";
  return "Geral e entrada";
}

/**
 * Pergunta ao servidor se o canal é válido, 400 ms depois da última mudança. Devolve o
 * erro com os campos (422 ou conflito) ou `null`. Falha de rede não bloqueia: o servidor
 * confere de novo ao salvar.
 */
function useLiveValidation(
  body: Json | null,
  channelId: string | undefined,
  enabled: boolean,
): ApiError | null {
  const [result, setResult] = useState<{ key: string; err: ApiError | null }>({
    key: "",
    err: null,
  });
  const key = body && enabled ? JSON.stringify(body) : "";
  useEffect(() => {
    if (!key) return;
    const ctl = new AbortController();
    const t = setTimeout(() => {
      const q = channelId ? `?channel_id=${encodeURIComponent(channelId)}` : "";
      post("channels/validate" + q, JSON.parse(key), { signal: ctl.signal })
        .then(() => setResult({ key, err: null }))
        .catch((e: unknown) => {
          if (ctl.signal.aborted) return;
          const blocking = e instanceof ApiError && e.errors.length > 0 ? e : null;
          setResult({ key, err: blocking });
        });
    }, 400);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [key, channelId]);
  // resultado de um corpo antigo não vale para o atual
  return key && result.key === key ? result.err : null;
}

/**
 * Interface de rede de uma entrada ou saída UDP/RTP. Com os papéis definidos em
 * Sistema → Rede, só as de mídia aparecem (US-1.2); antes disso, campo livre.
 */
function InterfaceField({
  c,
  set,
  err,
  path,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  err: ApiError | null;
  path: string;
}) {
  const net = useNetwork();
  const items = net.data?.items ?? [];
  const configured = items.some((n) => n.role !== "unused");
  if (!configured) {
    return (
      <Bound
        c={c}
        set={set}
        err={err}
        path={path}
        label="Interface de rede"
        hint="Vazio = a rota padrão do servidor."
      />
    );
  }
  const current = String(getPath(c, path) ?? "");
  const media = items.filter((n) => n.role === "media");
  const options: [string, string][] = [
    ["", "Padrão do servidor"],
    ...media.map((n): [string, string] => [
      n.name,
      `${n.name} (mídia${n.link ? "" : ", sem link"})`,
    ]),
  ];
  // valor salvo numa interface que deixou de ser de mídia: aparece para o erro fazer sentido
  if (current && !media.some((n) => n.name === current)) {
    options.push([current, `${current} (não é de mídia)`]);
  }
  return (
    <Bound
      c={c}
      set={(p, v) => set(p, v === "" ? undefined : v)}
      err={err}
      path={path}
      label="Interface de rede"
      hint="Só as de mídia, definidas em Sistema → Rede."
      type="select"
      options={options}
    />
  );
}

function UdpFields({
  c,
  set,
  err,
  base,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  err: ApiError | null;
  base: string;
}) {
  return (
    <div className="form-grid">
      <Bound
        c={c}
        set={set}
        err={err}
        path={`${base}.address`}
        label="Endereço IP"
        hint="Unicast ou multicast (239.x.x.x)."
      />
      <Bound c={c} set={set} err={err} path={`${base}.port`} label="Porta" type="number" />
      <InterfaceField c={c} set={set} err={err} path={`${base}.interface`} />
    </div>
  );
}

function SrtFields({
  c,
  set,
  err,
  base,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  err: ApiError | null;
  base: string;
}) {
  const mode = String(getPath(c, `${base}.mode`) ?? "caller");
  return (
    <div className="form-grid">
      <Bound
        c={c}
        set={set}
        err={err}
        path={`${base}.mode`}
        label="Modo"
        type="select"
        options={[
          ["caller", "Caller (liga para o destino)"],
          ["listener", "Listener (espera conexão)"],
          ["rendezvous", "Rendezvous"],
        ]}
      />
      {mode !== "listener" && (
        <Bound c={c} set={set} err={err} path={`${base}.address`} label="Endereço" />
      )}
      <Bound c={c} set={set} err={err} path={`${base}.port`} label="Porta" type="number" />
      <Bound
        c={c}
        set={set}
        err={err}
        path={`${base}.latency_ms`}
        label="Latência (ms)"
        type="number"
        hint="Pela internet: 4 × o RTT, no mínimo 500."
      />
      <Bound c={c} set={set} err={err} path={`${base}.stream_id`} label="Stream ID" />
      <SecretInput c={c} set={set} err={err} path={`${base}.passphrase`} label="Passphrase (AES)" />
    </div>
  );
}

function OutputsEditor({
  c,
  set,
  err,
  ports,
}: {
  c: Json;
  set: (p: string, v: unknown) => void;
  err: ApiError | null;
  ports: [string, string][];
}) {
  const outputs = (c.outputs as Json[]) ?? [];
  const [kind, setKind] = useState("udp");
  return (
    <>
      {outputs.length === 0 && <p className="muted">Nenhuma saída. Adicione o destino do sinal.</p>}
      {outputs.map((o, i) => {
        const base = `outputs[${i}]`;
        const k = String(o.kind);
        return (
          <fieldset key={String(o.id ?? i)} className="block">
            <legend>
              {String(o.name)} <span className="muted">({k.toUpperCase()})</span>
            </legend>
            <div className="form-grid">
              <Bound c={c} set={set} err={err} path={`${base}.name`} label="Nome" />
              {["udp", "rtp", "srt"].includes(k) &&
                (getPath(c, "config.oneseg") != null || o.program === "oneseg") && (
                  <Bound
                    c={c}
                    set={set}
                    err={err}
                    path={`${base}.program`}
                    label="Programa"
                    type="select"
                    fallback="main"
                    options={[
                      ["main", "Principal"],
                      ["oneseg", "1seg (PIP)"],
                    ]}
                  />
                )}
            </div>
            {(k === "udp" || k === "rtp") && (
              <UdpFields c={c} set={set} err={err} base={`${base}.udp`} />
            )}
            {k === "srt" && <SrtFields c={c} set={set} err={err} base={`${base}.srt`} />}
            {k === "hls" && (
              <div className="form-grid">
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`${base}.hls.segment_s`}
                  label="Segmento (s)"
                  type="number"
                />
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`${base}.hls.playlist_size`}
                  label="Segmentos na playlist"
                  type="number"
                />
                <Field
                  label="Perfis (largura×altura@kbit/s)"
                  hint="Ex.: 1280x720@3500, 640x360@800"
                >
                  {(fid) => (
                    <input
                      id={fid}
                      defaultValue={((getPath(c, `${base}.hls.renditions`) as Json[]) ?? [])
                        .map((r) => `${r.width}x${r.height}@${r.bitrate_kbps}`)
                        .join(", ")}
                      onBlur={(e) =>
                        set(
                          `${base}.hls.renditions`,
                          e.target.value
                            .split(",")
                            .map((s) => /(\d+)x(\d+)@(\d+)/.exec(s.trim()))
                            .filter(Boolean)
                            .map((m) => ({
                              width: Number(m![1]),
                              height: Number(m![2]),
                              bitrate_kbps: Number(m![3]),
                            })),
                        )
                      }
                    />
                  )}
                </Field>
              </div>
            )}
            {k === "sdi" && (
              <div className="form-grid">
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`${base}.sdi.sdi_port_id`}
                  label="Porta SDI"
                  type="select"
                  options={ports}
                />
                <Bound
                  c={c}
                  set={set}
                  err={err}
                  path={`${base}.sdi.format`}
                  label="Formato"
                  type="select"
                  options={[
                    ["1080i59.94", "1080i 59,94"],
                    ["720p59.94", "720p 59,94"],
                    ["1080p29.97", "1080p 29,97"],
                    ["1080i50", "1080i 50"],
                    ["720p50", "720p 50"],
                  ]}
                />
                <Check
                  c={c}
                  set={set}
                  path={`${base}.sdi.genlock`}
                  label="Travar na referência (genlock)"
                />
              </div>
            )}
            {k !== "hls" && k !== "sdi" && (
              <>
                <Field label="Cifra BISS">
                  {(fid) => (
                    <select
                      id={fid}
                      value={String(getPath(c, `${base}.biss.mode`) ?? "")}
                      onChange={(e) =>
                        set(`${base}.biss`, e.target.value ? { mode: e.target.value } : undefined)
                      }
                    >
                      <option value="">Sem BISS</option>
                      <option value="1">BISS-1</option>
                      <option value="e">BISS-E</option>
                    </select>
                  )}
                </Field>
                {getPath(c, `${base}.biss`) !== undefined && (
                  <div className="form-grid">
                    <SecretInput
                      c={c}
                      set={set}
                      err={err}
                      path={`${base}.biss.key`}
                      label="Chave"
                      hint="BISS-1: 12 dígitos hexadecimais; BISS-E: 16."
                    />
                    {String(getPath(c, `${base}.biss.mode`)) === "e" && (
                      <SecretInput
                        c={c}
                        set={set}
                        err={err}
                        path={`${base}.biss.id`}
                        label="ID injetado (14 hex)"
                      />
                    )}
                  </div>
                )}
              </>
            )}
            {err?.fieldMessage(base) && !err.errors.some((e) => e.field.startsWith(base + ".")) && (
              <p className="error">{err.fieldMessage(base)}</p>
            )}
            {/* erro do tipo da saída (ex.: SDI fora do decoder) não tem campo próprio */}
            {err?.fieldMessage(`${base}.kind`) && (
              <p className="error" role="alert">
                {err.fieldMessage(`${base}.kind`)}
              </p>
            )}
            <button
              className="btn ghost"
              onClick={() =>
                set(
                  "outputs",
                  outputs.filter((_, j) => j !== i),
                )
              }
            >
              Remover saída
            </button>
          </fieldset>
        );
      })}
      <div className="row">
        <select
          aria-label="Tipo da nova saída"
          value={kind}
          onChange={(e) => setKind(e.target.value)}
        >
          <option value="udp">UDP</option>
          <option value="rtp">RTP</option>
          <option value="srt">SRT</option>
          <option value="hls">HLS (Íris)</option>
          {c.type === "decoder" && <option value="sdi">SDI</option>}
        </select>
        <button
          className="btn"
          onClick={() => {
            const o = structuredClone(NEW_OUTPUT[kind]);
            // saída SDI nova: a primeira porta que gera sinal (Mini Monitor), não um número fixo
            if (o.kind === "sdi" && ports[0]) (o.sdi as Json).sdi_port_id = ports[0][0];
            set("outputs", [...outputs, o]);
          }}
        >
          Adicionar saída
        </button>
      </div>
      {c.type !== "decoder" && (
        <p className="muted">
          Saída SDI só existe no canal <strong>Decoder (rede → SDI)</strong>: para levar um sinal
          que chega por SRT até a placa, crie um canal Decoder com essa entrada e a saída SDI.
        </p>
      )}
    </>
  );
}
