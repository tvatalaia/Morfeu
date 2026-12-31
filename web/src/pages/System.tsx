/**
 * Saúde do servidor (US-10.5): leitura atual, 24 h por minuto, GPU, rede, capacidade
 * e portas SDI.
 */
import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { errorText, get, post } from "../api/client";
import { Sparkline } from "../components/ui";
import { useAuth } from "../auth/context";
import Network from "./Network";
import CaptionsVocabulary from "../components/CaptionsVocabulary";
import "./editor.css";

interface Snapshot {
  at: string;
  cpu_pct: number | null;
  cpu_cores: number;
  load_1m: number | null;
  mem_pct: number | null;
  mem_total_bytes: number | null;
  disk_pct: number | null;
  temp_c: number | null;
  gpus: {
    index: number;
    name: string;
    util_pct: number;
    encoder_pct: number;
    mem_used_mib: number;
    mem_total_mib: number;
    temp_c: number | null;
  }[];
  net: Record<string, { rx_mbps: number; tx_mbps: number }>;
}

interface Point {
  minute: string;
  avg: number;
  min: number;
  max: number;
}

const SERIES: { metric: string; label: string; unit: string }[] = [
  { metric: "cpu_pct", label: "CPU", unit: "%" },
  { metric: "mem_pct", label: "Memória", unit: "%" },
  { metric: "disk_pct", label: "Disco", unit: "%" },
  { metric: "temp_c", label: "Temperatura", unit: "°C" },
  { metric: "gpu_util_pct", label: "GPU", unit: "%" },
  { metric: "gpu_enc_pct", label: "NVENC", unit: "%" },
];

function History({ metric, label, unit }: { metric: string; label: string; unit: string }) {
  const q = useQuery({
    queryKey: ["health-history", metric],
    queryFn: () => get<{ points: Point[] }>(`system/health/history?metric=${metric}`),
    refetchInterval: 60_000,
  });
  const pts = q.data?.points ?? [];
  if (pts.length < 2)
    return (
      <div className="block spark">
        <strong>{label}</strong>
        <p className="muted">O gráfico aparece depois de alguns minutos de coleta.</p>
      </div>
    );
  const peak = Math.max(...pts.map((p) => p.max));
  return (
    <div className="block spark">
      <Sparkline points={pts} label={label} unit={unit} height={56} />
      <span className="muted">
        Pico em 24 h: {peak.toFixed(1)} {unit}
      </span>
    </div>
  );
}

const pct = (v: number | null | undefined) =>
  v === null || v === undefined ? "—" : `${v.toFixed(0)}%`;

interface SdiPort {
  id: string;
  model: string;
  present: boolean;
  used_by: string | null;
  input?: boolean;
  output?: boolean;
}

/** Entrada (Mini Recorder), saída (Mini Monitor) ou as duas. */
function direction(p: SdiPort): string {
  const i = p.input !== false;
  const o = p.output !== false;
  return i && o ? "Entrada e saída" : i ? "Entrada" : "Saída";
}

export default function System() {
  const { can } = useAuth();
  const h = useQuery({
    queryKey: ["health"],
    queryFn: () => get<Snapshot>("system/health"),
    refetchInterval: 5_000,
  });
  const cap = useQuery({
    queryKey: ["capacity"],
    queryFn: () =>
      get<{
        cpu: { used_cores: number; limit_cores: number; total_cores: number };
        nvenc_sessions: { used: number };
        running_channels: number;
      }>("system/capacity"),
    refetchInterval: 15_000,
  });
  const hw = useQuery({
    queryKey: ["hardware"],
    queryFn: () => get<{ sdi_ports: SdiPort[] }>("system/hardware"),
  });
  const qc = useQueryClient();
  const [probe, setProbe] = useState<{ busy: boolean; msg?: string; error?: boolean }>({
    busy: false,
  });
  const detect = async () => {
    setProbe({ busy: true });
    try {
      const r = await post<{
        sdi_ports: SdiPort[];
        probe: { found: number; plugin: boolean; error: string | null };
      }>("system/hardware/detect");
      qc.setQueryData(["hardware"], r);
      const { found, error } = r.probe;
      setProbe({
        busy: false,
        error: Boolean(error) || found === 0,
        msg: error
          ? `Detecção não concluída: ${error}`
          : found === 0
            ? "Nenhuma placa encontrada. Confira o driver no menu Diagnóstico → Placas DeckLink."
            : `${found} ${found === 1 ? "porta encontrada" : "portas encontradas"}.`,
      });
    } catch (e) {
      setProbe({ busy: false, error: true, msg: errorText(e) });
    }
  };
  const s = h.data;
  const nets = Object.entries(s?.net ?? {});
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Sistema</h1>
          <p className="muted">
            Atualizado a cada 5 segundos. O histórico guarda a média por minuto.
          </p>
        </div>
      </div>
      {h.isError && <div className="notice error">Não foi possível ler a saúde do servidor.</div>}
      {s && (
        <table className="grid">
          <tbody>
            <tr>
              <th>CPU</th>
              <td className="num">
                {pct(s.cpu_pct)} de {s.cpu_cores} núcleos
                {s.load_1m !== null && `, carga ${s.load_1m.toFixed(2)}`}
              </td>
            </tr>
            <tr>
              <th>Memória</th>
              <td className="num">
                {pct(s.mem_pct)}
                {s.mem_total_bytes && ` de ${(s.mem_total_bytes / 2 ** 30).toFixed(0)} GiB`}
              </td>
            </tr>
            <tr>
              <th>Disco de dados</th>
              <td className="num">{pct(s.disk_pct)}</td>
            </tr>
            <tr>
              <th>Temperatura</th>
              <td className="num">
                {s.temp_c === null ? "Sem sensor" : `${s.temp_c.toFixed(0)} °C`}
              </td>
            </tr>
            {s.gpus.length === 0 ? (
              <tr>
                <th>GPU</th>
                <td className="muted">Nenhuma NVIDIA encontrada; a codificação usa a CPU.</td>
              </tr>
            ) : (
              s.gpus.map((g) => (
                <tr key={g.index}>
                  <th>GPU {g.index}</th>
                  <td className="num">
                    {g.name}: {g.util_pct.toFixed(0)}% geral, NVENC {g.encoder_pct.toFixed(0)}%,
                    memória {g.mem_used_mib.toFixed(0)} de {g.mem_total_mib.toFixed(0)} MiB
                    {g.temp_c !== null && `, ${g.temp_c.toFixed(0)} °C`}
                  </td>
                </tr>
              ))
            )}
            {nets.map(([iface, r]) => (
              <tr key={iface}>
                <th>Rede {iface}</th>
                <td className="num">
                  recebe {r.rx_mbps.toFixed(1)} Mbit/s, envia {r.tx_mbps.toFixed(1)} Mbit/s
                </td>
              </tr>
            ))}
            {cap.data && (
              <tr>
                <th>Capacidade</th>
                <td className="num">
                  {cap.data.running_channels} canais no ar usando{" "}
                  {cap.data.cpu.used_cores.toFixed(1)} de {cap.data.cpu.limit_cores.toFixed(1)}{" "}
                  núcleos reservados para vídeo; {cap.data.nvenc_sessions.used} sessões NVENC
                </td>
              </tr>
            )}
          </tbody>
        </table>
      )}
      <h2>Últimas 24 horas</h2>
      <div className="spark-grid">
        {SERIES.filter((x) => !x.metric.startsWith("gpu") || (s?.gpus.length ?? 0) > 0).map((x) => (
          <History key={x.metric} {...x} />
        ))}
      </div>
      {can("channel.write") && <Network />}
      <div className="section-head">
        <h2>Portas SDI</h2>
        {can("system.configure") && (
          <button className="btn" onClick={() => void detect()} disabled={probe.busy}>
            {probe.busy ? "Detectando…" : "Detectar placas"}
          </button>
        )}
      </div>
      {probe.msg && (
        <div className={`notice ${probe.error ? "error" : "info"}`} role="status">
          {probe.msg}
        </div>
      )}
      {hw.data?.sdi_ports.length === 0 && (
        <p className="muted">
          Nenhuma placa DeckLink encontrada. Depois de instalar a placa e o driver, clique em
          Detectar placas.
        </p>
      )}
      <table className="grid">
        <tbody>
          {(hw.data?.sdi_ports ?? []).map((p) => (
            <tr key={p.id}>
              <th>{p.id}</th>
              <td>{p.model}</td>
              <td>{direction(p)}</td>
              <td>
                {!p.present ? (
                  <strong>Ausente</strong>
                ) : p.used_by ? (
                  `Em uso por ${p.used_by}`
                ) : (
                  "Livre"
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <CaptionsVocabulary canEdit={can("system.configure")} />
    </>
  );
}
