/** Leitura das caixas do vocabulário da legenda automática. */

/** Uma correção por linha: `errado => certo`. Linhas sem `=>` são ignoradas. */
export function parseFixes(text: string): [string, string][] {
  return text
    .split("\n")
    .map((l) => l.split("=>"))
    .filter((p) => p.length === 2 && p[0].trim() && p[1].trim())
    .map(([a, b]) => [a.trim(), b.trim()]);
}

export function parseTerms(text: string): string[] {
  return text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
}
