/** Contexto da sessão (separado do provedor para o fast refresh do Vite). */
import { createContext, useContext } from "react";
import type { Me } from "../api/types";

export type Phase = "loading" | "setup" | "login" | "change-password" | "ready";

export interface Auth {
  phase: Phase;
  me: Me | null;
  can: (permission: string) => boolean;
  refresh: () => Promise<void>;
  login: (username: string, password: string) => Promise<void>;
  logout: () => Promise<void>;
}

export const AuthCtx = createContext<Auth | null>(null);

/** Disparado quando uma consulta recebe 401 (sessão expirou ou foi encerrada). */
export const UNAUTHORIZED_EVENT = "morfeu:unauthorized";

export function useAuth(): Auth {
  const a = useContext(AuthCtx);
  if (!a) throw new Error("useAuth fora do AuthProvider");
  return a;
}
