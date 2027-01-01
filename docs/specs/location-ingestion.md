# Secure location ingestion specification

The [local Rust integration](../../apps/server/README.md) exercises authentication, membership, consent and revocation against a local Supabase Auth and PostgreSQL with synthetic users. The same behaviour on a hosted project remains unverified. Use no real location data. Production consent, retention and customer visibility still require review.

## 1. Principle
The client supplies *a position*. It never supplies *who it is*, *which product*, or *whether it may report*. Those come from a
verified token plus a product-owned membership record, server side.

## 2. Request pipeline (every step fails closed; the first failure ends the request)
1. **Transport**: TLS only; body size cap (suggest 2 KiB); JSON only; reject unknown fields (`extra=forbid`).
2. **Authenticate**: bearer JWT verified against the issuer's JWKS (Supabase Auth: `SUPABASE_JWKS_URL`).
   Allowlist algorithms (asymmetric only: ES256 or RS256; never `none`, never HS*), require `iss`, `aud`, `exp`, `sub`,
   `session_id` and role `authenticated`; reject anonymous users; enforce `nbf` when present (Supabase Auth does not send it); leeway at most 30 s; cache JWKS with key-id rotation handling; reject on any verification error. No fallback.
3. **Resolve identity** (server side): `sub` -> product membership table owned by the product, giving
   `product_id`, `provider_ref`, status (`active`, not suspended/expired), and role. The route names the product
   (`/v1/{bhive|recon}/locations`) and only that product's membership is read: zero or multiple matches -> deny.
   One person may hold a membership in each product, with separate consent, duty and visibility. `provider_ref` is
   derived here; product or provider fields in the body are rejected.
4. **Authorize the session**: the provider has an active work session / on-duty state and an **explicit, current consent record**
   to share location for that purpose. No session or consent -> 403 and nothing is stored.
5. **Rate limit** per `(product_id, provider_ref)` and per IP/device: sustained 1 update/s, burst 5, 429 with `Retry-After`;
   a separate lower limit on failed auth. Limits are enforced before any Redis write.
6. **Validate observation** (`geo/validation.py`): finite coordinates in range, timezone-aware time, age <= 60 s, <= 5 s in the
   future, accuracy <= 100 m, Redis latitude limit +/-85.05112878.
7. **Plausibility**: reject impossible jumps: implied speed from the last accepted fix > 70 m/s (about 250 km/h) after allowing for the
   combined accuracy radii; require monotonically increasing `observed_at` (the store enforces newest-wins atomically).
8. **Replay**: an exact duplicate or older observation is a no-op (`accepted=false`), never an overwrite. For stronger replay
   resistance add a per-session monotonic sequence number signed into the request (design option; needs mobile client work).
9. **Write**: `RedisLocationStore.update` under the derived `(product_id, provider_ref)`. Persist to PostgreSQL only
   meaningful events (`h4.geo_location_events`: session start/end, arrival, departure, safety), never a breadcrumb trail.
10. **Respond**: `{accepted, request_id}` only. Never echo coordinates, other providers, or internal errors.

## 3. Reading locations (tracking)
- **Customers** may read a provider's position only for **their own authorized, active job**, and only while that job is in a
  trackable state. Server derives customer identity and job from the token; the job maps to exactly one provider. No
  radius search or provider listing is ever exposed to customers.
- **Pre-assignment** (matching/dispatch) runs server side inside the product's backend and returns assignment results, not raw
  coordinates. If a customer-facing "nearby" is wanted, return a coarse count or ETA band computed by routing, never positions.
- Precision tiers (proposal): exact only for the assigned provider on an active job; otherwise rounded/cell-level or none.
- Staff access is role-checked and audit-logged (who, which provider, why, when), without logging the coordinates.

`POST /v1/{bhive|recon}/providers/nearby` is for the product's backend only and returns provider
references in distance order, with no positions or distances ([contract](../../apps/server/README.md)).

## 4. Data handling
- Redis: ephemeral, TTL <= 60 s by default, product-scoped keys, never exposed to clients, never financial truth.
- PostgreSQL events: minimal fields, retained for a limited time and purged by the maintenance
  role (`h4_maintenance` + `h4.purge_expired_location_events`). Deletion on provider request must be supported (open item). See the [design decisions](../design-decisions.md).
- Logs: request ID, product, provider reference, outcome, counts. **No coordinates, tokens, or JWT claims** (enforced by
  `h4/obs.py` redaction, tested). Access logs must not include query strings; coordinates travel in bodies, not URLs.
- Secrets: service-role keys, JWT secrets and DB credentials stay server-side in secret storage; never in clients, repos or logs.

## 5. Threats considered
| Threat | Control |
|---|---|
| Spoofed identity / product in body | forbidden fields; identity from token + membership |
| Forged or replayed token | JWKS verification, `exp`/`aud`/`iss`, short TTL; reject unknown `kid` |
| Cross-product read via same provider ID | product-qualified keys `{ns}:{PRODUCT}:...` and RLS roles per product |
| Location replay / out-of-order overwrite | atomic newest-wins Lua script, microsecond ordering |
| Teleport / spoofed GPS | plausibility check, accuracy cap, (future) attestation and anomaly review |
| Stalking via tracking API | job-scoped authorization, precision tiers, audit, no listing endpoints |
| Enumeration | uniform 404/403 for unauthorized targets; no distinguishing messages |
| Abuse / volume | per-provider and per-IP limits, body cap |
| Data leakage via logs/errors | redaction, generic error bodies, request IDs for support correlation |
| Redis exposure / loss | localhost/private network + ACL + TLS in production; loss means "offline until heartbeat" |

## 6. Not decided
Consent wording and legal basis, customer-visible precision, retention periods, mobile attestation, Redis ACL/TLS/HA topology,
rate-limit numbers beyond the proposals above, speed threshold tuning with field data, routing/ETA provider.
