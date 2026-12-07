import { MutationCache, QueryCache, QueryClient } from "@tanstack/react-query";
import { UNAUTHORIZED_EVENT } from "../auth/context";
import { ApiError } from "./client";

/** Sessão expirada em qualquer consulta: avisa o `AuthProvider`, que volta ao login. */
export function makeQueryClient() {
  const onError = (e: unknown) => {
    if (e instanceof ApiError && e.status === 401)
      window.dispatchEvent(new Event(UNAUTHORIZED_EVENT));
  };
  return new QueryClient({
    queryCache: new QueryCache({ onError }),
    mutationCache: new MutationCache({ onError }),
    defaultOptions: {
      queries: {
        staleTime: 2_000,
        retry: (n, e) => !(e instanceof ApiError && e.status < 500) && n < 2,
      },
    },
  });
}
