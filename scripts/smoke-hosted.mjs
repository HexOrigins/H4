// Checks a running hosted server with one synthetic BHIVE provider who is on duty and has consented.
// Needs H4_URL, SUPABASE_URL, SUPABASE_PUBLISHABLE_KEY, TEST_EMAIL, TEST_PASSWORD, BHIVE_KEY and PROVIDER_REF.
// It signs that test user out at the end. Never point it at an account a person uses.
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";

const need = (name) => process.env[name] ?? assert.fail(name + " is not set");
const h4 = need("H4_URL").replace(/\/$/, "");
const auth = need("SUPABASE_URL").replace(/\/$/, "") + "/auth/v1";
const apikey = need("SUPABASE_PUBLISHABLE_KEY");
const key = need("BHIVE_KEY");
const provider = need("PROVIDER_REF");

const call = async (url, { headers = {}, body, method = "POST" } = {}) => {
  const response = await fetch(url, {
    method,
    headers: { "Content-Type": "application/json", ...headers },
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(15_000),
  });
  const text = await response.text();
  return { status: response.status, body: text ? JSON.parse(text) : null };
};
const bearer = (credential) => ({ Authorization: "Bearer " + credential });
async function until(what, seconds, attempt) {
  const end = Date.now() + seconds * 1000;
  for (;;) {
    const result = await attempt().catch((error) => ({ error: error.message }));
    if (result.done) return result.value;
    assert.ok(Date.now() < end, `${what}: ${JSON.stringify(result)}`);
    await delay(3000);
  }
}
const here = { lat: 26.1224, lng: -80.1373 };
const position = () => ({ ...here, accuracy_m: 5, observed_at: new Date().toISOString() });
const search = (credential = key, point = here) =>
  call(h4 + "/v1/bhive/providers/nearby", {
    headers: bearer(credential),
    body: { ...point, radius_m: 1000 },
  });

await until("ready", 120, async () => {
  const { status } = await call(h4 + "/readyz", { method: "GET" });
  return { done: status === 200, status };
});
console.log("ok ready");

const signIn = await call(auth + "/token?grant_type=password", {
  headers: { apikey },
  body: { email: need("TEST_EMAIL"), password: need("TEST_PASSWORD") },
});
assert.equal(signIn.status, 200, "sign-in failed");
const token = signIn.body.access_token;
const send = (product = "bhive") =>
  call(`${h4}/v1/${product}/locations`, { headers: bearer(token), body: position() });

const first = await send();
assert.deepEqual([first.status, first.body.accepted], [200, true], JSON.stringify(first));
console.log("ok location accepted");

await delay(1100);
assert.equal((await send("recon")).status, 403);
assert.equal((await search("0".repeat(48))).status, 401);
console.log("ok no membership in the other product, and a wrong product key is refused");

// A restarted live store answers 503 for up to a minute; keep the position fresh meanwhile.
await until("search", 90, async () => {
  await send();
  const found = await search();
  return { done: found.status === 200, status: found.status, value: found };
}).then((found) => assert.ok(found.body.providers?.includes(provider), JSON.stringify(found.body)));
console.log("ok nearby finds the provider");

await delay(1100);
const outside = await search(key, { lat: 40.7, lng: -74 });
assert.deepEqual([outside.status, outside.body.outcome], [200, "outside_coverage"]);
console.log("ok outside coverage is not an empty list");

const signOut = await call(auth + "/logout", { headers: { apikey, ...bearer(token) } });
assert.equal(signOut.status, 204, "sign-out failed");
await delay(1100);
assert.equal((await send()).status, 403);
const after = await search();
assert.equal(after.status, 200, JSON.stringify(after));
// Others may be nearby.
assert.equal(after.body.providers.includes(provider), false, JSON.stringify(after.body));
console.log("ok sign-out hides the provider and refuses the old token");
