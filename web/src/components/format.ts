/** Formatação de datas, durações e taxas para o painel (pt-BR). */

export function fmtTime(iso: string | null | undefined): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return d.toLocaleString("pt-BR", { dateStyle: "short", timeStyle: "medium" });
}

export function fmtDuration(s: number | null | undefined): string {
  if (s === null || s === undefined) return "em aberto";
  if (s < 60) return `${s.toFixed(0)} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`;
  return `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min`;
}

export function fmtKbps(k: number | null | undefined): string {
  if (k === null || k === undefined) return "—";
  return k >= 1000 ? `${(k / 1000).toFixed(2)} Mbit/s` : `${k.toFixed(0)} kbit/s`;
}
