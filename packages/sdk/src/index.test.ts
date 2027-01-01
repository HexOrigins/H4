// Request and response handling with a stand-in fetch. The real server is proven by
// scripts/test-ingestion.mjs.
import assert from "node:assert/strict";
import test from "node:test";
import { findNearbyProviders, sendLocation, UnexpectedResponseError } from "./index.ts";

const location = { lat: 1, lng: 2, accuracy_m: 3, observed_at: "2026-12-31T00:00:00Z" };
const options = { baseUrl: "https://h4.invalid/", product: "recon", token: "t", location } as const;
const answer = (status: number, body: string, headers?: Record<string, string>) => async () =>
  new Response(body, { status, ...(headers && { headers }) });

test("sends the contract request", async () => {
  let sent: [string, RequestInit | undefined] | undefined;
  await sendLocation({
    ...options,
    fetch: async (input, init) => {
      sent = [String(input), init];
      return Response.json({ accepted: true, request_id: "r" });
    },
  });
  assert.ok(sent);
  const [url, init] = sent;
  assert.equal(url, "https://h4.invalid/v1/recon/locations");
  assert.equal(init?.method, "POST");
  assert.equal(init?.redirect, "error");
  assert.deepEqual(init?.headers, {
    "Content-Type": "application/json",
    Authorization: "Bearer t",
  });
  assert.equal(init?.body, JSON.stringify(location));
});

test("maps a contract error and its retry delay", async () => {
  const fetch = answer(429, '{"request_id":"r"}', { "retry-after": "2" });
  assert.deepEqual(await sendLocation({ ...options, fetch }), {
    ok: false,
    status: 429,
    error: "throttled",
    requestId: "r",
    retryAfterSeconds: 2,
  });
});

test("rejects answers outside the contract", async () => {
  for (const [status, body] of [
    [404, ""],
    [200, '{"request_id":"r"}'],
    [200, "null"],
    [500, '{"request_id":"r"}'],
    [403, "<html>"],
  ] as const) {
    await assert.rejects(
      sendLocation({ ...options, fetch: answer(status, body) }),
      UnexpectedResponseError,
      `${status} ${body}`,
    );
  }
});

test("never sends a token without TLS", async () => {
  const fetch = async () => assert.fail("fetch was called");
  await assert.rejects(
    sendLocation({ ...options, baseUrl: "http://h4.invalid", fetch }),
    TypeError,
  );
});

test("refuses a token or base URL that could leak, without quoting it", async () => {
  const fetch = async () => assert.fail("fetch was called");
  for (const bad of [
    { token: "" },
    { token: "SECRET\nTAIL" },
    { token: "SECRET\u0000" },
    { baseUrl: "https://user:SECRET@h4.invalid" },
    { baseUrl: "https://h4.invalid?key=SECRET" },
    { baseUrl: "https://h4.invalid#SECRET" },
  ]) {
    await assert.rejects(
      sendLocation({ ...options, ...bad, fetch }),
      (error: unknown) => error instanceof TypeError && !error.message.includes("SECRET"),
    );
  }
});

test("leaves out a retry delay that is not a number of seconds", async () => {
  const fetch = answer(429, '{"request_id":"r"}', {
    "retry-after": "Fri, 01 Jan 2027 00:00:00 GMT",
  });
  const result = await sendLocation({ ...options, fetch });
  assert.ok(!result.ok && !("retryAfterSeconds" in result));
});

const KEY = "k".repeat(32);
const nearby = {
  baseUrl: "https://h4.invalid",
  product: "bhive",
  key: KEY,
  query: { lat: 1, lng: 2, radius_m: 500 },
} as const;

test("nearby: sends the key and reads both outcomes", async () => {
  let sent: [string, RequestInit | undefined] | undefined;
  const result = await findNearbyProviders({
    ...nearby,
    fetch: async (input, init) => {
      sent = [String(input), init];
      return Response.json({
        outcome: "found",
        providers: ["a"],
        truncated: false,
        request_id: "r",
      });
    },
  });
  assert.deepEqual(result, {
    ok: true,
    outcome: "found",
    providers: ["a"],
    truncated: false,
    requestId: "r",
  });
  assert.equal(sent?.[0], "https://h4.invalid/v1/bhive/providers/nearby");
  assert.equal(new Headers(sent?.[1]?.headers).get("authorization"), `Bearer ${KEY}`);
  const fetch = answer(200, '{"outcome":"outside_coverage","request_id":"r"}');
  assert.deepEqual(await findNearbyProviders({ ...nearby, fetch }), {
    ok: true,
    outcome: "outside_coverage",
    requestId: "r",
  });
});

test("nearby: a failure is never an empty list", async () => {
  const fetch = answer(503, '{"request_id":"r"}');
  assert.deepEqual(await findNearbyProviders({ ...nearby, fetch }), {
    ok: false,
    status: 503,
    error: "unavailable",
    requestId: "r",
  });
  for (const body of [
    '{"request_id":"r"}',
    '{"outcome":"found","request_id":"r"}',
    '{"outcome":"found","providers":[1],"truncated":false,"request_id":"r"}',
  ]) {
    await assert.rejects(
      findNearbyProviders({ ...nearby, fetch: answer(200, body) }),
      UnexpectedResponseError,
    );
  }
});

test("nearby: never sends or quotes a key that could leak", async () => {
  const fetch = async () => assert.fail("fetch was called");
  for (const bad of [
    { baseUrl: "http://h4.invalid" },
    { key: "SECRET" },
    { key: `SECRET${"k".repeat(32)}\n` },
  ]) {
    await assert.rejects(
      findNearbyProviders({ ...nearby, ...bad, fetch }),
      (error: unknown) => error instanceof TypeError && !error.message.includes("SECRET"),
    );
  }
});

test("an unknown product is refused before anything is sent", async () => {
  const fetch = async () => assert.fail("fetch was called");
  const product = "other" as unknown as "bhive";
  await assert.rejects(findNearbyProviders({ ...nearby, product, fetch }), TypeError);
  await assert.rejects(sendLocation({ ...options, product, fetch }), TypeError);
});
