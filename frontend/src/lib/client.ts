import type { Deal, DealInput, DealPatch, FieldDetail, ListResponse, PipelinePayload } from '../state/types';

const BASE = '/api/v1';
const API_KEY_HEADER = 'x-pipeline-key';
const KEY_STORAGE = 'pipeline-api-key';

/** Fired on the first 401 so the App can offer the locked-mode key bar (§7 / decision 3). */
export const UNAUTHORIZED_EVENT = 'pipeline-unauthorized';

/** One error shape for every non-2xx response; status + machine-readable code are fixed
 * per §5, details carry field-level validation when present. */
export class ApiClientError extends Error {
  status: number;
  code: string;
  details?: FieldDetail[];

  constructor(status: number, code: string, message: string, details?: FieldDetail[]) {
    super(message);
    this.name = 'ApiClientError';
    this.status = status;
    this.code = code;
    this.details = details;
  }
}

/** The one 409 a client must treat specially (§5): refetch /pipeline and reconcile. */
export function isVersionConflict(error: unknown): boolean {
  return error instanceof ApiClientError && error.code === 'VERSION_CONFLICT';
}

export function isUnauthorized(error: unknown): boolean {
  return error instanceof ApiClientError && error.status === 401;
}

/** Human-readable text for a failed write; domain codes get the friendliest mapping. */
export function describeApiError(error: unknown, fallback = 'Something went wrong'): string {
  if (error instanceof ApiClientError) {
    switch (error.code) {
      case 'VERSION_CONFLICT':
        return 'Someone changed this deal — the board was refreshed to catch up.';
      case 'NOT_ADVANCEABLE':
        return 'This deal can’t advance any further.';
      case 'NO_RETURN_PATH':
        return 'There’s no stage left to return to.';
      case 'RATE_LIMITED':
        return 'Too many changes at once — try again in a moment.';
      default:
        return error.message || fallback;
    }
  }
  return fallback;
}

// --- Locked mode: optional API key for writes (dev leaves it unset = open mode) ---

export function readApiKey(): string | null {
  try {
    const value = window.localStorage.getItem(KEY_STORAGE);
    return value || null;
  } catch {
    return null; // storage blocked ⇒ stay in open mode
  }
}

export function writeApiKey(key: string | null): void {
  try {
    if (key) window.localStorage.setItem(KEY_STORAGE, key);
    else window.localStorage.removeItem(KEY_STORAGE);
  } catch {
    /* private mode — session-only fallback */
  }
}

async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const headers = new Headers(options.headers);
  headers.set('accept', 'application/json');
  if (typeof options.body === 'string' && !headers.has('content-type')) {
    headers.set('content-type', 'application/json');
  }
  const apiKey = readApiKey();
  if (apiKey) headers.set(API_KEY_HEADER, apiKey);

  const res = await fetch(BASE + path, { ...options, headers });

  if (!res.ok) {
    let code = `HTTP_${res.status}`;
    let message = `Request failed with status ${res.status}`;
    let details: FieldDetail[] | undefined;
    try {
      const parsed = JSON.parse(await res.text()) as {
        error?: { code?: string; message?: string; details?: FieldDetail[] };
      };
      if (parsed.error) {
        code = parsed.error.code ?? code;
        message = parsed.error.message ?? message;
        details = parsed.error.details;
      }
    } catch {
      /* non-JSON body: keep the generic message — never leak internals (§5) */
    }
    if (res.status === 401) window.dispatchEvent(new CustomEvent(UNAUTHORIZED_EVENT));
    throw new ApiClientError(res.status, code, message, details);
  }

  if (res.status === 204) return undefined as unknown as T;
  const text = await res.text();
  return (text ? JSON.parse(text) : undefined) as unknown as T;
}

/** The §5 surface. Same-origin only — no VITE_* config, no secrets in the bundle (§7). */
export const api = {
  pipeline: () => request<PipelinePayload>('/pipeline'),
  listDeals: (page: number, pageSize = 50) =>
    request<ListResponse>(
      `/deals?${new URLSearchParams({ page: String(page), pageSize: String(Math.min(pageSize, 100)) })}`,
    ),
  createDeal: (input: DealInput, idempotencyKey: string) =>
    request<Deal>('/deals', {
      method: 'POST',
      body: JSON.stringify(input),
      headers: { 'idempotency-key': idempotencyKey },
    }),
  patchDeal: (id: string, patch: DealPatch, ifMatch: string) =>
    request<Deal>(`/deals/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
      headers: { 'if-match': ifMatch },
    }),
  deleteDeal: (id: string) => request<void>(`/deals/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  advance: (id: string) => request<Deal>(`/deals/${encodeURIComponent(id)}/advance`, { method: 'POST', body: '{}' }),
  returnDeal: (id: string) => request<Deal>(`/deals/${encodeURIComponent(id)}/return`, { method: 'POST', body: '{}' }),
};
