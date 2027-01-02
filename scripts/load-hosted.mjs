// Sends positions for many synthetic BHIVE providers to a hosted server and reports what it answered.
// Needs H4_URL, SUPABASE_URL, SUPABASE_PUBLISHABLE_KEY, TEST_PASSWORD and BHIVE_KEY. The users
// h4-load-<1..PROVIDERS>@example.com must exist, on duty and consented. Optional: PROVIDERS (50), SECONDS (120),
// INTERVAL (4).
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";

const need = (name) => process.env[name] ?? assert.fail(name + " is not set");
const h4 = need("H4_URL").replace(/\/$/, "");
const auth = need("SUPABASE_URL").replace(/\/$/, "") + "/auth/v1";
const count = Number(process.env.PROVIDERS ?? 50);
const seconds = Number(process.env.SECONDS ?? 120);
const interval = Number(process.env.INTERVAL ?? 4) * 1000;

const post = async (url, headers, body) => {
  const started = performance.now();
  try {
    const response = await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json", ...headers },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(15_000),
    });
    const text = await response.text();
    return { status: response.status, ms: performance.now() - started, body: text && JSON.parse(text) };
  } catch (error) {
    return { status: error.name, ms: performance.now() - started };
  }
};

// Supabase limits password sign-ins, so they are spread out and retried.
const tokens = [];
for (let n = 1; n <= count; n++) {
  for (;;) {
    const answer = await post(
      auth + "/token?grant_type=password",
      { apikey: need("SUPABASE_PUBLISHABLE_KEY") },
      { email: `h4-load-${n}@example.com`, password: need("TEST_PASSWORD") },
    );
    if (answer.status === 200) {
      tokens.push(answer.body.access_token);
      break;
    }
    assert.equal(answer.status, 429, "sign-in failed");
    await delay(10_000);
  }
  await delay(300);
}
console.log(`signed in ${tokens.length}`);

const end = Date.now() + seconds * 1000;
const updates = [];
const searches = [];
const drivers = tokens.map(async (token, n) => {
  await delay((interval * n) / tokens.length);
  while (Date.now() < end) {
    const answer = await post(
      h4 + "/v1/bhive/locations",
      { Authorization: "Bearer " + token },
      { lat: 26.1 + n * 0.0002, lng: -80.14, accuracy_m: 5, observed_at: new Date().toISOString() },
    );
    updates.push(answer);
    await delay(interval * (0.9 + Math.random() * 0.2));
  }
});
const dispatcher = (async () => {
  while (Date.now() < end) {
    await delay(5000);
    searches.push(
      await post(
        h4 + "/v1/bhive/providers/nearby",
        { Authorization: "Bearer " + need("BHIVE_KEY") },
        { lat: 26.11, lng: -80.14, radius_m: 20_000, limit: 500 },
      ),
    );
  }
})();
await Promise.all([...drivers, dispatcher]);

const report = (name, answers) => {
  const statuses = {};
  for (const { status } of answers) statuses[status] = (statuses[status] ?? 0) + 1;
  const times = answers.map((a) => a.ms).sort((a, b) => a - b);
  const at = (share) => Math.round(times[Math.floor((times.length - 1) * share)] ?? 0);
  console.log(name, JSON.stringify(statuses), `p50 ${at(0.5)}ms p95 ${at(0.95)}ms max ${at(1)}ms`);
};
report("updates", updates);
report("searches", searches);
const answered = searches.filter((s) => s.status === 200);
const found = answered.filter((s) => s.body.outcome === "found").map((s) => s.body.providers.length);
if (found.length < answered.length)
  console.log(`${answered.length - found.length} searches were outside coverage: check the market`);
if (found.length) console.log("providers found per search", Math.min(...found), "to", Math.max(...found));
