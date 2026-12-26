/**
 * Editor da transmissão nova do re-mux (ADR-009, H2): modo, guarda, recepção parcial e, por
 * camada, segmentos, modulação, código, entrelaçamento e de qual camada da entrada vem o
 * conteúdo. Mostra a capacidade de cada camada enquanto edita e avisa quando o que chega
 * não cabe (o excesso seria descartado).
 */
import type { components } from "../api/schema";
import { Field } from "../components/ui";
import {
  CODE_RATES,
  GUARDS,
  describeLayer,
  fmt,
  LAYER_NAMES,
  MODULATIONS,
  interleavings,
  layerMbps,
  layoutFromTmcc,
  segmentsTotal,
  withMode,
  type Layer,
  type Layout,
} from "./remuxForm";

type LayerUse = components["schemas"]["LayerUse"];

interface Props {
  value: Layout;
  onChange: (l: Layout) => void;
  /** TMCC que chega (do relatório), para copiar. */
  incoming?: Layout;
  /** Conteúdo que chega em cada camada da entrada. */
  inputLayers?: LayerUse[];
  error: (field: string) => string | undefined;
}

export default function LayoutEditor({ value, onChange, incoming, inputLayers, error }: Props) {
  const total = segmentsTotal(value);
  const setLayer = (i: number, p: Partial<Layer>) =>
    onChange({ ...value, layers: value.layers.map((x, k) => (k === i ? { ...x, ...p } : x)) });
  const ti = interleavings(value.mode);
  const rateIn = (src?: string) => inputLayers?.find((u) => u.layer === src)?.in_mbps;
  const sel = (
    label: string,
    field: string,
    v: string,
    opts: { value: string; label: string }[],
    on: (v: string) => void,
  ) => (
    <Field label={label} error={error(field)}>
      {(id, invalid) => (
        <select id={id} value={v} aria-invalid={invalid} onChange={(e) => on(e.target.value)}>
          {opts.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
      )}
    </Field>
  );
  const plain = (xs: readonly (string | number)[]) =>
    xs.map((x) => ({ value: String(x), label: String(x) }));
  return (
    <div className="layout-editor">
      <div className="form-grid">
        {sel("Modo", "layout.mode", String(value.mode), plain([1, 2, 3]), (v) =>
          onChange(withMode(value, Number(v) as Layout["mode"])),
        )}
        {sel("Intervalo de guarda", "layout.guard", value.guard, plain(GUARDS), (v) =>
          onChange({ ...value, guard: v as Layout["guard"] }),
        )}
      </div>
      <label className="check">
        <input
          type="checkbox"
          checked={value.partial}
          onChange={(e) => onChange({ ...value, partial: e.target.checked })}
        />
        Recepção parcial (1SEG na camada A, com 1 segmento)
      </label>
      {error("layout.partial") && <p className="error">{error("layout.partial")}</p>}
      {incoming && (
        <button
          type="button"
          className="btn ghost"
          onClick={() => onChange(layoutFromTmcc(incoming))}
        >
          Copiar a transmissão que está chegando
        </button>
      )}
      {value.layers.map((l, i) => {
        const cap = layerMbps(value.guard, l);
        const got = rateIn(l.source);
        const over = got != null && got > cap;
        const f = (k: string) => `layout.layers[${i}].${k}`;
        return (
          <fieldset key={i} className="block layer-card">
            <legend>Camada {LAYER_NAMES[i]}</legend>
            <div className="form-grid">
              <Field label="Segmentos" error={error(f("segments"))}>
                {(id, invalid) => (
                  <input
                    id={id}
                    inputMode="numeric"
                    aria-invalid={invalid}
                    value={String(l.segments)}
                    onChange={(e) => setLayer(i, { segments: Number(e.target.value) || 0 })}
                  />
                )}
              </Field>
              {sel("Modulação", f("modulation"), l.modulation, plain(MODULATIONS), (v) =>
                setLayer(i, { modulation: v as Layer["modulation"] }),
              )}
              {sel("Código (FEC)", f("code_rate"), l.code_rate, plain(CODE_RATES), (v) =>
                setLayer(i, { code_rate: v as Layer["code_rate"] }),
              )}
              {sel("Entrelaçamento", f("interleaving"), String(l.interleaving), plain(ti), (v) =>
                setLayer(i, { interleaving: Number(v) }),
              )}
              {sel(
                "Conteúdo",
                f("source"),
                l.source ?? "",
                [
                  ...LAYER_NAMES.map((n) => ({ value: n, label: `Camada ${n} da entrada` })),
                  { value: "", label: "Nenhum (só nulos)" },
                ],
                (v) => setLayer(i, { source: (v || undefined) as Layer["source"] }),
              )}
            </div>
            <p className={over ? "error" : "muted"}>
              Leva {fmt(cap)} Mbit/s
              {got != null &&
                (over
                  ? `, mas a camada ${l.source} chega com ${fmt(got)} Mbit/s: o excesso seria descartado.`
                  : ` · a camada ${l.source} chega com ${fmt(got)} Mbit/s.`)}
            </p>
            {value.layers.length > 1 && i === value.layers.length - 1 && (
              <button
                type="button"
                className="btn ghost"
                onClick={() => onChange({ ...value, layers: value.layers.slice(0, -1) })}
              >
                Remover camada {LAYER_NAMES[i]}
              </button>
            )}
          </fieldset>
        );
      })}
      <div className="row">
        <span className={total === 13 ? "muted" : "error"}>
          {total} de 13 segmentos{total === 13 ? "" : ": as camadas precisam somar 13"}
        </span>
        {value.layers.length < 3 && (
          <button
            type="button"
            className="btn ghost"
            onClick={() =>
              onChange({
                ...value,
                layers: [
                  ...value.layers,
                  {
                    segments: Math.max(1, 13 - total),
                    modulation: "64QAM",
                    code_rate: "3/4",
                    interleaving: ti[2],
                  },
                ],
              })
            }
          >
            Adicionar camada {LAYER_NAMES[value.layers.length]}
          </button>
        )}
      </div>
      {error("layout.layers") && <p className="error">{error("layout.layers")}</p>}
    </div>
  );
}

/** Uso de cada camada com o re-mux remontando (no ar). */
export function LayerUseTable({ layout, layers }: { layout: Layout; layers: LayerUse[] }) {
  return (
    <div className="table-scroll">
      <table className="grid">
        <thead>
          <tr>
            <th>Camada</th>
            <th>Transmissão</th>
            <th>Chega</th>
            <th>Leva</th>
            <th>Sai</th>
            <th>Descartados</th>
          </tr>
        </thead>
        <tbody>
          {layers.map((u, i) => {
            const l = layout.layers[i];
            return (
              <tr key={u.layer}>
                <td>
                  {u.layer}
                  {l?.source && l.source !== u.layer ? ` (de ${l.source})` : ""}
                </td>
                <td>{l ? describeLayer(l) : "—"}</td>
                <td>{fmt(u.in_mbps)}</td>
                <td>{u.capacity_mbps == null ? "—" : fmt(u.capacity_mbps)}</td>
                <td>{u.out_mbps == null ? "—" : fmt(u.out_mbps)}</td>
                <td className={u.dropped ? "error" : undefined}>{u.dropped}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <p className="muted small">Taxas em Mbit/s, sem os pacotes nulos.</p>
    </div>
  );
}
