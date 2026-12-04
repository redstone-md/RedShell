import { CHANGE_HEADER, CHANGE_HEADER_VALUE } from "../protocol/index.ts";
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

/** How long a `rate_limited` answer says to wait, in ms; `null` for any other error. */
export function rateLimitMs(error: unknown): number | null {
  return error instanceof ApiRequestError && error.code === "rate_limited" ? (error.retryAfterSecs ?? 30) * 1000 : null;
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
  if (status === 503) return "unavailable";
  return "internal";
}

function isApiError(value: unknown): value is ApiError {
  return typeof value === "object" && value !== null && "code" in value && "message" in value;
}

/** The headers of a request: JSON when it has a body, and the change header on all but GET. */
function headersFor(method: Method, body: unknown): Record<string, string> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (method !== "GET") headers[CHANGE_HEADER] = CHANGE_HEADER_VALUE;
  return headers;
}

/** A body as JSON, or `null` when there is none or it isn't JSON (a proxy's error page). */
function parseBody(text: string): unknown {
  try {
    return text ? JSON.parse(text) : null;
  } catch {
    return null;
  }
}

/** The error a 4xx or 5xx answer carries, or one made from its status when its body isn't an `ApiError`. */
const errorOf = (response: Response, parsed: unknown): ApiError =>
  isApiError(parsed) ? parsed : { code: codeForStatus(response.status), message: response.statusText || `HTTP ${response.status}` };

/** What the HTTP layer hands to the app: losing the sign-in, and confirming it's the user. */
export interface HttpHooks {
  /** The sign-in is gone (401 `unauthorized`). A wrong password is a 401 too, but not this. */
  onUnauthorized?: () => void;
  /**
   * A change needs a recent re-authentication (403 `reauth_required`): settles once the user
   * confirmed it's them, and the request is then sent once more; rejects when they declined.
   */
  reauthenticate?: () => Promise<void>;
}

/**
 * JSON over fetch with the session cookie. Every state-changing request carries the page's
 * Origin (the browser adds it) and `X-RedShell: 1`, which the server checks: a page of another
 * site can't add that header without a CORS preflight. A change refused for want of a recent
 * re-authentication is retried here, once, after `hooks.reauthenticate`, so no screen handles
 * `reauth_required` itself. Returns the parsed body; responses are trusted to match the
 * server's types, as they are generated from the same source.
 */
export function createHttp(fetchFn: FetchFn, hooks: HttpHooks = {}) {
  async function request<T>(method: Method, path: string, body?: unknown, retried = false): Promise<T> {
    let response: Response;
    try {
      response = await fetchFn(path, {
        method,
        credentials: "same-origin",
        headers: headersFor(method, body),
        body: body === undefined ? undefined : JSON.stringify(body),
      });
    } catch (cause) {
      throw new NetworkError(cause);
    }
    const parsed = parseBody(await response.text());
    if (response.ok) return parsed as T;
    const error = errorOf(response, parsed);
    if (error.code === "unauthorized") hooks.onUnauthorized?.();
    if (error.code === "reauth_required" && hooks.reauthenticate && !retried) {
      await hooks.reauthenticate();
      return request<T>(method, path, body, true);
    }
    throw new ApiRequestError(response.status, error);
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
