import { describe, expect, it, vi } from "vitest";
import { askReauth, settleReauth } from "../state/reauth";
import { ApiRequestError, createHttp, type FetchFn } from "./http";
import type { ApiError } from "./types";

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });
const reauthRequired = () => json(403, { code: "reauth_required", message: "Confirm it's you." } satisfies ApiError);

/** A server that answers with `replies` in turn and records what it was sent. */
function server(...replies: Response[]) {
  const sent: RequestInit[] = [];
  const fetchFn: FetchFn = (_path, init) => {
    sent.push(init);
    return Promise.resolve(replies.shift() ?? json(500, { code: "internal", message: "no reply" }));
  };
  return { sent, fetchFn };
}

describe("the HTTP layer", () => {
  it("sends the change header on changes, and not on reads", async () => {
    const { sent, fetchFn } = server(json(200, {}), json(200, {}));
    const http = createHttp(fetchFn);
    await http.get("/api/account");
    await http.delete("/api/account/sessions/2");
    expect(new Headers(sent[0]?.headers).has("x-redshell")).toBe(false);
    expect(new Headers(sent[1]?.headers).get("x-redshell")).toBe("1");
  });

  it("asks the user to confirm it's them, then sends the change once more", async () => {
    const { sent, fetchFn } = server(reauthRequired(), json(200, { done: true }));
    const reauthenticate = vi.fn(() => Promise.resolve());
    const result = await createHttp(fetchFn, { reauthenticate }).delete("/api/account/sessions/2");
    expect(result).toEqual({ done: true });
    expect(reauthenticate).toHaveBeenCalledOnce();
    expect(sent).toHaveLength(2);
  });

  it("gives up after one retry, and when the user declines", async () => {
    const twice = server(reauthRequired(), reauthRequired());
    const again = createHttp(twice.fetchFn, { reauthenticate: () => Promise.resolve() }).post("/api/pair/KX74MP/approve");
    await expect(again).rejects.toBeInstanceOf(ApiRequestError);

    const declined = server(reauthRequired());
    const cancel = new DOMException("no", "AbortError");
    const refused = createHttp(declined.fetchFn, { reauthenticate: () => Promise.reject(cancel) }).post("/api/pair/KX74MP/approve");
    await expect(refused).rejects.toBe(cancel);
    expect(declined.sent).toHaveLength(1);
  });

  it("reads an error page that isn't JSON by its status", async () => {
    const { fetchFn } = server(new Response("<h1>Payload Too Large</h1>", { status: 413 }));
    await expect(createHttp(fetchFn).post("/api/hosts", {})).rejects.toMatchObject({ status: 413, code: "bad_request" });
  });
});

describe("confirming it's the user", () => {
  it("shares one answer between the changes that wait for it", async () => {
    const first = askReauth();
    const second = askReauth();
    expect(second).toBe(first);
    settleReauth(true);
    await expect(Promise.all([first, second])).resolves.toEqual([undefined, undefined]);

    const declined = askReauth();
    settleReauth(false);
    await expect(declined).rejects.toMatchObject({ name: "AbortError" });
  });
});
