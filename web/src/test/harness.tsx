/** Montagem das telas nos testes: cache novo, rota em memória e sessão falsa. */
import type { ReactNode } from "react";
import { render } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { vi } from "vitest";
import { AuthCtx, type Auth } from "../auth/context";

export type Handler = (
  method: string,
  path: string,
  body: unknown,
) => { status?: number; json?: unknown } | undefined;

/** Troca o `fetch` por um roteador simples; devolve as chamadas feitas. */
export function mockApi(handler: Handler) {
  const calls: { method: string; path: string; body: unknown; headers: Record<string, string> }[] =
    [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const method = init.method ?? "GET";
      const path = url.replace(/^\/api\/v1\//, "");
      const body = init.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ method, path, body, headers: (init.headers as Record<string, string>) ?? {} });
      const r = handler(method, path, body) ?? {
        status: 404,
        json: { code: "NOT_FOUND", title: "Não encontrado" },
      };
      const status = r.status ?? 200;
      return new Response(status === 204 ? null : JSON.stringify(r.json ?? {}), { status });
    }),
  );
  return calls;
}

export function fakeAuth(perms: string[] = []): Auth {
  return {
    phase: "ready",
    me: {
      kind: "user",
      user: {
        id: "u1",
        username: "op",
        display_name: "Operadora",
        role: "operator",
        must_change_password: false,
      },
      permissions: perms,
    },
    can: (p) => perms.includes(p),
    refresh: async () => {},
    login: async () => {},
    logout: async () => {},
  };
}

export function renderAt(ui: ReactNode, { path = "/", route = "/", perms = [] as string[] } = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <AuthCtx.Provider value={fakeAuth(perms)}>
        <MemoryRouter initialEntries={[path]}>
          <Routes>
            <Route path={route} element={ui} />
            <Route path="*" element={<p>outra página</p>} />
          </Routes>
        </MemoryRouter>
      </AuthCtx.Provider>
    </QueryClientProvider>,
  );
}
