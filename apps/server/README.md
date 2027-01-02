# Local HTTPS location ingestion and nearby search

The server verifies real Supabase Auth access tokens and reads membership, duty and location
consent from PostgreSQL on every request. Local only: it refuses any issuer or database that is not on
127.0.0.1, and the binary exits unless enabled.

```bash
docker compose -f docker/compose.dev.yml up -d --wait postgres
cargo build --locked -p h4-server
pnpm install --frozen-lockfile
node scripts/test-ingestion.mjs   # needs docker, openssl, redis-server and redis-cli on PATH
```

The test starts a digest-pinned Supabase Auth container and a disposable database and Redis, uses synthetic
users, and removes all of them on exit.

| Variable | Value |
|---|---|
| `H4_ENV`, `H4_ENABLE_LOCAL_INGEST` | `local`, `1` |
| `H4_LOCAL_DIR` | private directory holding `cert.pem`, `key.pem` and `redis.sock` |
| `H4_AUTH_ISSUER` | `http://127.0.0.1:<port>`; keys are read from `/.well-known/jwks.json` |
| `H4_DATABASE_URL` | a login role that is a member of `h4_authz` only |
| `H4_PORT` | optional: port to listen on; any free one when unset |
| `H4_BHIVE_KEY_SHA256`, `H4_RECON_KEY_SHA256` | optional: SHA-256 (64 hex characters) of that product's backend key |
| `H4_BHIVE_COVERAGE_DATABASE_URL`, `H4_RECON_COVERAGE_DATABASE_URL` | with it: a login role that is a member of that product's `h4_<product>_runtime` only |

A product's nearby route exists only when both of its variables are set; setting one alone, or giving both products
the same key, stops startup. Make a key with `openssl rand -hex 32`, give it to that product's backend and give the
server only `printf %s "$KEY" | sha256sum`.

The server listens for HTTPS on 127.0.0.1 only and prints its address. SIGTERM or Ctrl-C stops new connections,
gives running requests up to 10 seconds and exits 0. Give a supervisor longer than that before it kills the process.

## Hosted mode

`H4_ENV=hosted` with `H4_ENABLE_INGEST=1`. Nothing here has run on a real host yet. Differences from local mode:

| Variable | Hosted value |
|---|---|
| `H4_AUTH_ISSUER` | `https://` URL without a trailing slash, such as `https://<project>.supabase.co/auth/v1` |
| `H4_DATABASE_URL` and the coverage URLs | any network host name; TLS is required and the certificate and host name are checked |
| `H4_DATABASE_CA_FILE` | optional PEM of the authority that signed the database certificate, when no public one did |
| `H4_ISSUER_CA_FILE` | the same for the issuer |
| `H4_REDIS_URL` | `rediss://` URL, or `redis://` only to a private-network service name or 127.0.0.1 |
| `H4_PORT` | required |
| `H4_LISTEN_ADDRESS` | optional, default `0.0.0.0` |

`H4_LOCAL_DIR` is not used. The server speaks **plain HTTP** in hosted mode, so run it only behind a platform proxy
that terminates TLS, such as Render's, and never expose its port directly. It accepts HTTP/1.1 only and closes a
connection that sends no complete request headers for 125 seconds. Connect the database directly or through a
session-mode pooler: revocation uses `LISTEN` and the coverage lookup sets a role.

## GET /healthz and /readyz

Neither takes a credential, and both answer with an empty body. `/healthz` is 200 while the process serves.
`/readyz` is 200 only if, in the last 7 seconds, a background check had signing keys, got an answer from the
authorization database and Redis accepted a write, else 503. A request never reaches a store itself. Coverage logins and the revocation listener are
not checked, and neither is the search warm-up below, so a ready server can still answer 503 to a nearby search.

## POST /v1/bhive/locations and /v1/recon/locations

The contract is [`crates/contracts`](../../crates/contracts); TypeScript callers use
[`packages/sdk`](../../packages/sdk).

Send one Authorization Bearer token and application/json up to 2048 bytes.
The body requires numeric lat, lng and accuracy_m plus an RFC 3339 observed_at
with an explicit offset. Unknown fields and query strings are rejected.
The route names the product whose membership to check; the server derives identity and capacity from the token
and database. A `product` field in the body is rejected, and so is a body that is not a JSON object.

HTTP 200 returns accepted and request_id. Duplicate and older observations
return accepted=false. Errors return only request_id. The X-Request-ID header
matches the body. Authentication failures return 401, denied membership 403,
invalid observations 422, query strings 400, slow bodies 408, oversized bodies 413, unsupported content 415,
throttling 429 with Retry-After, and busy or unavailable storage 503.

The local process handles one update at a time. Up to 1024 others wait up to a second; beyond either, 503. At most
1024 tokens are being verified at once.
Before a request takes a place, its token is verified and its user limited to ten requests at once, then one a
second.
Each provider may send five updates at once, then one a second. Apps should add a little
random delay to their reporting timer, so that many providers do not send at the same instant. Failed authorization has a separate three-attempt
budget with one refill every two seconds. These limits reset on process restart.
A lost Redis connection is replaced without restarting the server. After Redis itself restarts, observations taken
before the server reconnected are refused, and a provider returns once it sends a newer one.

When Redis starts empty, restarts or loses its data, or after updates could not be accepted for over 30 seconds (Redis
refusing writes, signing keys or the database unavailable, the server down), nearby search answers 503 for 60 seconds.
Providers on duty must therefore send a position at least every 30 seconds. Redis must use `maxmemory-policy
noeviction`, or the server does not start. Until every provider
on duty has had that long to report, an empty result would not mean nobody is there. Location updates are accepted
throughout.

## POST /v1/bhive/providers/nearby and /v1/recon/providers/nearby

For a product's backend only, never a browser or app. Send that product's key as the one Authorization Bearer
value; a provider's token is refused, and so is the other product's key (401). The key does not work on the location
routes.

The body is a JSON object: `lat`, `lng`, `radius_m` (above 0, at most 50000, straight-line) and optionally `limit`
(1 to 500, default 50). Unknown fields and query strings are rejected. A 200 is one of:

```json
{ "outcome": "found", "providers": ["ref-1"], "truncated": false, "request_id": "..." }
{ "outcome": "outside_coverage", "request_id": "..." }
```

`providers` holds provider references, closest first, with no position or distance. Only providers that
`h4.provider_visible` allows at the time of the search are listed. H4 does not check qualifications and assigns
nobody. `outside_coverage` means the point is in none of the product's enabled markets; whether providers are inside a
market is not checked. If coverage, Redis or authorization cannot be established (including the warm-up above), a stored row cannot be read, or
checking candidates takes over 3 seconds, the answer is 503, never an empty list. Latitudes beyond +/-85.05112878
inside a market are 422.

Each product may search ten times at once, then once a second; wrong keys have a separate three-attempt budget.
A search waits up to a second for the one before it, then answers 503.

## Authorization and revocation

A write needs a verified ES256 or RS256 token for a signed-in, non-anonymous user, a live Auth session,
and a membership in that route's product that is active, on duty, consented and has capacity. One person may belong
to both products; membership, consent, stored position and visibility are separate. Sign-out and ban apply to both. Only the newest duty and
consent row counts. The tables and the four functions the server may call are in `supabase/migrations/`.

| Change | Next write | Stored position |
|---|---|---|
| Consent, duty, status, capacity or membership changed by a product backend | denied | deleted within seconds |
| Sign-out, ban, user deletion, or expiry by time | denied | expires within 60 seconds |
| Database unreachable by the server when the change is made | refused (503) | deleted on reconnect, or expires within 60 seconds |

Deletion normally follows within a second; a very large backlog of changes takes longer, up to the 60 second
expiry. Anything that reads positions must check `h4.provider_visible` for each one (`LiveStore::nearby` takes that
check as an argument), so a position awaiting expiry is not shown.

Signing keys are cached for at most 10 minutes and refetched when a token names an unknown key, at most once
per 10 seconds.

Hosted authentication, TLS to the database, distributed limits and publishing the SDK remain separate work.
