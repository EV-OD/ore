/**
 * The Go API. Every call resolves to {ok: true, ...data} or {ok: false, error},
 * the same shape the old server actions returned, so pages use useAction().
 */
export type Result<T = object> = ({ ok: true } & T) | { ok: false; error: string };

export class ApiError extends Error {
  constructor(message: string, public status: number, public body?: Record<string, unknown>) {
    super(message);
  }
}

/** fetch JSON or throw ApiError; a 401 sends the browser to the sign-in page */
export async function api<T = unknown>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(`/api${path}`, {
    method,
    headers: body === undefined ? undefined : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: "same-origin",
  });
  const text = await res.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = { error: text };
  }
  if (!res.ok) {
    const b = (data ?? {}) as Record<string, unknown>;
    if (res.status === 401 && !path.startsWith("/login") && !path.startsWith("/me/password")) {
      const next = location.pathname + location.search;
      if (!location.pathname.startsWith("/login")) location.assign(`/login?next=${encodeURIComponent(next)}`);
    }
    throw new ApiError(String(b.error ?? res.statusText), res.status, b);
  }
  return data as T;
}

/** like api() but never throws: for useAction */
export async function call<T extends object = object>(method: string, path: string, body?: unknown): Promise<Result<T>> {
  try {
    const v = await api<T | null>(method, path, body);
    return { ok: true, ...(v && typeof v === "object" && !Array.isArray(v) ? v : {}) } as Result<T>;
  } catch (e) {
    return { ok: false, error: (e as Error).message };
  }
}

export const get = <T,>(path: string) => api<T>("GET", path);
