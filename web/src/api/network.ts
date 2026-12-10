/** Interfaces de rede e papéis (US-1.2), usados em Sistema → Rede e no editor. */
import { useQuery } from "@tanstack/react-query";
import { get } from "./client";

export interface Nic {
  name: string;
  mac: string | null;
  addresses: string[];
  speed_mbps: number | null;
  link: boolean;
  operstate: string;
  role: "management" | "media" | "unused";
  present: boolean;
}

export const ROLE_LABEL: Record<Nic["role"], string> = {
  management: "Gestão",
  media: "Mídia",
  unused: "Sem uso",
};

export function speedText(mbps: number | null): string {
  if (mbps === null) return "—";
  return mbps >= 1000 && mbps % 1000 === 0 ? `${mbps / 1000} Gbit/s` : `${mbps} Mbit/s`;
}

/** Lista das interfaces (também usada pelo editor de saídas). */
export function useNetwork(enabled = true) {
  return useQuery({
    queryKey: ["network"],
    queryFn: () => get<{ items: Nic[] }>("system/network"),
    refetchInterval: 5_000,
    enabled,
  });
}
