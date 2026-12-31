/**
 * Cliente da API REST (`/api/v1`, ver `docs/02-arquitetura/API_SPEC.md`).
 *
 * Os tipos dos contratos vêm de `schema.d.ts`, gerado do `openapi.yaml`
 * (`npm run gen:api`; a CI confere que o arquivo está em dia). Aqui ficam o
 * transporte, o token CSRF da sessão, o `If-Match` e a tradução dos erros
 * `application/problem+json` em mensagens por campo.
 */

/** Erro de um campo, como a API devolve em `errors[]`. */
export interface FieldIssue {
  field: string;
  code: string;
  message: string;
}

/** Erro da API (corpo problem+json). */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly errors: FieldIssue[];
  readonly body: Record<string, unknown>;

  constructor(status: number, body: Record<string, unknown>) {
    const detail = typeof body.detail === "string" ? body.detail : undefined;
    const title = typeof body.title === "string" ? body.title : undefined;
    super(detail ?? title ?? `Erro ${status}`);
    this.status = status;
    this.code = typeof body.code === "string" ? body.code : "HTTP_" + status;
    this.errors = Array.isArray(body.errors) ? (body.errors as FieldIssue[]) : [];
    this.body = body;
  }

  /** Mensagem do campo (aceita prefixo: `outputs[0]` acha `outputs[0].udp.port`). */
  fieldMessage(field: string): string | undefined {
    const exact = this.errors.find((e) => e.field === field);
    if (exact) return exact.message;
    return this.errors.find(
      (e) => e.field.startsWith(field + ".") || e.field.startsWith(field + "["),
    )?.message;
  }
}

let csrf: string | null = null;

/** Guarda o token CSRF (vem do login e do `/auth/me`). */
export function setCsrf(token: string | null) {
  csrf = token;
}

export interface RequestOptions {
  body?: unknown;
  ifMatch?: number;
  idempotencyKey?: string;
  signal?: AbortSignal;
}

/** Faz a chamada; 204 devolve `undefined`. */
export async function api<T = unknown>(
  method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE",
  path: string,
  opts: RequestOptions = {},
): Promise<T> {
  const headers: Record<string, string> = { Accept: "application/json" };
  if (opts.body !== undefined) headers["Content-Type"] = "application/json";
  if (method !== "GET" && csrf) headers["X-Morfeu-CSRF"] = csrf;
  if (opts.ifMatch !== undefined) headers["If-Match"] = `"${opts.ifMatch}"`;
  if (opts.idempotencyKey) headers["Idempotency-Key"] = opts.idempotencyKey;
  const res = await fetch(path.startsWith("/") ? path : `/api/v1/${path}`, {
    method,
    headers,
    credentials: "same-origin",
    body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
    signal: opts.signal,
  });
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  let data: unknown = undefined;
  try {
    data = text ? JSON.parse(text) : undefined;
  } catch {
    data = { detail: text };
  }
  if (!res.ok) {
    throw new ApiError(res.status, (data as Record<string, unknown>) ?? {});
  }
  return data as T;
}

export const get = <T>(path: string, signal?: AbortSignal) => api<T>("GET", path, { signal });
export const post = <T>(path: string, body?: unknown, opts: RequestOptions = {}) =>
  api<T>("POST", path, { ...opts, body: body ?? {} });
export const put = <T>(path: string, body: unknown) => api<T>("PUT", path, { body });
export const patch = <T>(path: string, body: unknown, ifMatch: number) =>
  api<T>("PATCH", path, { body, ifMatch });
export const del = (path: string, ifMatch?: number) => api<void>("DELETE", path, { ifMatch });

/** Mensagem legível de qualquer erro. */
export function errorText(e: unknown): string {
  if (e instanceof ApiError) {
    if (e.errors.length > 0 && e.message === `Erro ${e.status}`) return e.errors[0].message;
    return e.message;
  }
  if (e instanceof Error) return e.message;
  return String(e);
}
