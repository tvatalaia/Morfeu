/**
 * Sessão do painel: assistente inicial, login, troca obrigatória de senha e as
 * permissões (para esconder o que o perfil não pode fazer — a API recusa de qualquer
 * jeito).
 */
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { ApiError, get, post, setCsrf } from "../api/client";
import type { Me } from "../api/types";
import { AuthCtx, UNAUTHORIZED_EVENT, type Phase } from "./context";

export function AuthProvider({ children }: { children: ReactNode }) {
  const [phase, setPhase] = useState<Phase>("loading");
  const [me, setMe] = useState<Me | null>(null);

  const refresh = useCallback(async () => {
    try {
      const s = await get<{ completed: boolean }>("setup");
      if (!s.completed) {
        setPhase("setup");
        return;
      }
      const m = await get<Me>("auth/me");
      setCsrf(m.csrf_token ?? null);
      setMe(m);
      setPhase(m.user?.must_change_password ? "change-password" : "ready");
    } catch (e) {
      if (e instanceof ApiError && e.code === "PASSWORD_CHANGE_REQUIRED") {
        setPhase("change-password");
        return;
      }
      setMe(null);
      setPhase("login");
    }
  }, []);

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- só muda estado depois da resposta da API
    void refresh();
    const onUnauthorized = () => void refresh();
    window.addEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
  }, [refresh]);

  const login = useCallback(
    async (username: string, password: string) => {
      const r = await post<{ csrf_token: string }>("auth/login", { username, password });
      setCsrf(r.csrf_token);
      await refresh();
    },
    [refresh],
  );

  const logout = useCallback(async () => {
    try {
      await post("auth/logout");
    } finally {
      setCsrf(null);
      setMe(null);
      setPhase("login");
    }
  }, []);

  const can = useCallback((p: string) => me?.permissions.includes(p) ?? false, [me]);

  return (
    <AuthCtx.Provider value={{ phase, me, can, refresh, login, logout }}>
      {children}
    </AuthCtx.Provider>
  );
}
