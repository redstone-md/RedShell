import type { ApiError, ErrorCode } from "./types";

/** The server answered with an error body (`ApiError`). */
export class ApiRequestError extends Error {
  readonly status: number;
  readonly code: ErrorCode;
  readonly retryAfterSecs: number | null;

  constructor(status: number, body: ApiError) {
    super(body.message);
    this.name = "ApiRequestError";
    this.status = status;
    this.code = body.code;
    this.retryAfterSecs = body.retry_after_secs ?? null;
  }
}

/** The request never got an answer: offline, DNS, TLS, or the server is down. */
export class NetworkError extends Error {
  constructor(cause: unknown) {
    super("The server could not be reached", { cause });
    this.name = "NetworkError";
  }
}

export type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export type FetchFn = (input: string, init: RequestInit) => Promise<Response>;

/** Status → error code for responses whose body isn't an `ApiError` (a proxy's 502 page). */
function codeForStatus(status: number): ErrorCode {
  if (status === 401) return "unauthorized";
  if (status === 403) return "forbidden";
  if (status === 404) return "not_found";
  if (status === 409) return "conflict";
  if (status === 429) return "rate_limited";
  if (status < 500) return "bad_request";
  return "internal";
}

function isApiError(value: unknown): value is ApiError {
  return typeof value === "object" && value !== null && "code" in value && "message" in value;
}

/**
 * JSON over fetch with the session cookie. Every state-changing request carries the page's
 * Origin (the browser adds it), which the server checks. Returns the parsed body; responses
 * are trusted to match the server's types, as they are generated from the same source.
 */
export function createHttp(fetchFn: FetchFn, onUnauthorized: () => void) {
  async function request<T>(method: Method, path: string, body?: unknown): Promise<T> {
    let response: Response;
    try {
      response = await fetchFn(path, {
        method,
        credentials: "same-origin",
        headers: body === undefined ? undefined : { "Content-Type": "application/json" },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
    } catch (cause) {
      throw new NetworkError(cause);
    }
    const text = await response.text();
    const parsed: unknown = text ? JSON.parse(text) : null;
    if (!response.ok) {
      const error = isApiError(parsed)
        ? parsed
        : { code: codeForStatus(response.status), message: response.statusText || `HTTP ${response.status}` };
      // A wrong password is a 401 too (`invalid_credentials`); only a lost sign-in signs out.
      if (error.code === "unauthorized") onUnauthorized();
      throw new ApiRequestError(response.status, error);
    }
    return parsed as T;
  }

  return {
    get: <T>(path: string) => request<T>("GET", path),
    post: <T>(path: string, body?: unknown) => request<T>("POST", path, body ?? {}),
    put: <T>(path: string, body: unknown) => request<T>("PUT", path, body),
    patch: <T>(path: string, body: unknown) => request<T>("PATCH", path, body),
    delete: <T>(path: string, body?: unknown) => request<T>("DELETE", path, body),
  };
}

export type Http = ReturnType<typeof createHttp>;
