/**
 * Aba "1seg (PIP)" do canal: liga o programa 1seg, tirado da mesma entrada, com PIDs e
 * PMT próprios (como o "PIP Transport Stream" do Kyrion). As saídas escolhem o programa
 * e o MPTS junta os dois.
 */
import type { ApiError } from "../api/client";
import { Field } from "../components/ui";
import { getPath, type Json } from "./channelForm";
import { defaultOneseg, pidText } from "./oneseg";

type Set = (p: string, v: unknown) => void;

function Num({
  c,
  set,
  err,
  name,
  label,
  hint,
  pid,
  optional,
}: {
  c: Json;
  set: Set;
  err: ApiError | null;
  name: string;
  label: string;
  hint?: string;
  pid?: boolean;
  optional?: boolean;
}) {
  const path = `config.oneseg.${name}`;
  const v = getPath(c, path);
  const shown = pid && v != null ? pidText(v) : undefined;
  return (
    <Field
      label={label}
      hint={[shown, hint].filter(Boolean).join(" · ") || undefined}
      error={err?.fieldMessage(`oneseg.${name}`)}
    >
      {(id, invalid, describedBy) => (
        <input
          id={id}
          type="number"
          inputMode="numeric"
          aria-invalid={invalid}
          aria-describedby={describedBy}
          placeholder={optional ? "Sem" : undefined}
          value={v == null ? "" : String(v)}
          onChange={(e) => set(path, e.target.value === "" ? undefined : Number(e.target.value))}
        />
      )}
    </Field>
  );
}

export default function OneSegEditor({ c, set, err }: { c: Json; set: Set; err: ApiError | null }) {
  const on = getPath(c, "config.oneseg") != null;
  const audio = (getPath(c, "config.audio") as Json[] | undefined) ?? [];
  const msg = (name: string) => err?.fieldMessage(`oneseg.${name}`);
  return (
    <>
      <label className="check">
        <input
          type="checkbox"
          checked={on}
          onChange={(e) => set("config.oneseg", e.target.checked ? defaultOneseg(c) : undefined)}
        />
        Gerar o programa 1seg (PIP) desta entrada
      </label>
      <p className="muted">
        Mesma imagem e áudio do canal, reduzidos para celular, num TS próprio. Nas saídas, escolha
        "Programa 1seg"; no MPTS, adicione o canal de novo marcando o 1seg. Reinicie o canal para
        aplicar.
      </p>
      {on && (
        <>
          <h3>Vídeo e áudio</h3>
          <div className="form-grid">
            <Num c={c} set={set} err={err} name="width" label="Largura" hint="Até 320" />
            <Num c={c} set={set} err={err} name="height" label="Altura" hint="Até 240" />
            <Num
              c={c}
              set={set}
              err={err}
              name="video_bitrate_kbps"
              label="Vídeo (kbit/s)"
              hint="H.264 baseline, CBR"
            />
            <Num c={c} set={set} err={err} name="gop_frames" label="GOP (quadros)" />
            <Field label="Áudio de origem" error={msg("audio_track")}>
              {(id, invalid, describedBy) => (
                <select
                  id={id}
                  aria-invalid={invalid}
                  aria-describedby={describedBy}
                  value={String(getPath(c, "config.oneseg.audio_track") ?? 0)}
                  onChange={(e) => set("config.oneseg.audio_track", Number(e.target.value))}
                >
                  {audio.map((a, i) => (
                    <option key={i} value={i}>
                      Faixa {i + 1}
                      {a.lang ? ` (${String(a.lang)})` : ""}
                    </option>
                  ))}
                </select>
              )}
            </Field>
            <Field label="Codec do áudio" error={msg("audio_codec")}>
              {(id, invalid, describedBy) => (
                <select
                  id={id}
                  aria-invalid={invalid}
                  aria-describedby={describedBy}
                  value={String(getPath(c, "config.oneseg.audio_codec") ?? "he_aac_v2")}
                  onChange={(e) => set("config.oneseg.audio_codec", e.target.value)}
                >
                  <option value="he_aac_v2">HE-AAC v2</option>
                  <option value="he_aac_v1">HE-AAC v1</option>
                  <option value="aac_lc">AAC-LC</option>
                </select>
              )}
            </Field>
            <Num c={c} set={set} err={err} name="audio_bitrate_kbps" label="Áudio (kbit/s)" />
          </div>
          <h3>Programa e PIDs</h3>
          <div className="form-grid">
            <Num c={c} set={set} err={err} name="service_id" label="Service ID (programa)" />
            <Field label="Nome do serviço" error={msg("service_name")}>
              {(id, invalid, describedBy) => (
                <input
                  id={id}
                  aria-invalid={invalid}
                  aria-describedby={describedBy}
                  value={String(getPath(c, "config.oneseg.service_name") ?? "")}
                  onChange={(e) => set("config.oneseg.service_name", e.target.value)}
                />
              )}
            </Field>
            <Num c={c} set={set} err={err} name="pmt_pid" label="PID da PMT" pid />
            <Num c={c} set={set} err={err} name="video_pid" label="PID do vídeo" pid />
            <Num
              c={c}
              set={set}
              err={err}
              name="pcr_pid"
              label="PID do PCR"
              pid
              optional
              hint="Vazio: o PCR vai no vídeo"
            />
            <Num c={c} set={set} err={err} name="audio_pid" label="PID do áudio" pid />
            <Num
              c={c}
              set={set}
              err={err}
              name="caption_pid"
              label="PID da legenda"
              pid
              optional
              hint="Legenda ABNT do 1seg; vazio: sem legenda"
            />
            <Num
              c={c}
              set={set}
              err={err}
              name="mux_rate_kbps"
              label="Taxa do TS do 1seg (kbit/s)"
            />
          </div>
        </>
      )}
    </>
  );
}
