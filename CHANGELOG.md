# Changelog

New entries go at the end, under `Unreleased`. Nothing listed here is production-ready.

The v0.1.0 and v0.2.0 pre-releases were made before the public repository, so their tags are not in it.

## v0.1.0 (pre-release), 2027-01-01

- Rust and TypeScript workspace beside the earlier Python implementation, which is kept as a behavioral reference.
- Rust coordinate, resolution, distance and observation rules, and product-scoped provider keys.
- Redis provider availability with heartbeats, capacity, withdrawal, expiry and nearby search.
- Disabled-by-default loopback HTTPS location ingestion with token verification, consent and rate limits.

## v0.2.0 (pre-release), 2027-01-01

- Supabase Auth token verification, per-product membership, duty and consent, and removal of stored positions on
  revocation (local only; the authorization tables are proposed migrations).
- Rust CI, including an end-to-end authorization test.

## v0.3.0 (pre-release), 2027-01-02

- Product-scoped candidate filtering and ranking (`h4-matching`).
- Versioned API contract in Rust, generated TypeScript types and an SDK.
- Market coverage and WGS84 distance from Rust on PostGIS.
- `POST /v1/{product}/providers/nearby` for product backends. Location routes refuse a body sent as a bare JSON array.
- Licensed under AGPL-3.0-only and prepared for public development.
- Server lifecycle, 2027-01-01 (Claude agent; not deployed): `/healthz` and `/readyz`, an optional `H4_PORT`, a clean
  stop on SIGTERM, and Redis reconnection without a server restart. Still loopback only. Evidence: formatting, Clippy,
  the workspace tests including ignored ones, and `scripts/test-ingestion.mjs` with a Redis restart, all local.
  Blockers to hosting include TLS to PostgreSQL and Redis, a non-loopback listener behind a proxy, hosted sign-in (the
  issuer must be local), applied authorization migrations, and limits that are shared between instances.
- Review fixes, same day: nearby search answers 503 for 60 seconds after Redis starts, restarts or loses its data,
  instead of an empty list; `/readyz` also requires Redis to accept a write. Two independent agent reviews of the
  server lifecycle change found no way to replay a position, lose a withdrawal or cross products. The outdated note
  about batching visibility queries in `docs/design-decisions.md` was corrected.
- Nearby search also answers 503, then warms up again, after updates could not be accepted for over 30 seconds (Redis
  refusing writes, or signing keys, the database or the server unavailable), instead of an empty list. The server refuses a Redis that can evict
  keys.
- Capacity: update limits are per provider instead of one shared update a second, and simultaneous updates wait up to a
  second instead of being refused.
  Evidence, 2027-01-01, local release build on a shared 4-core machine, not deployed: 50 providers at one update per
  4 s were all accepted even when simultaneous; 500 were all accepted only when spread over at least a second.
- Open before hosting: one signed-in non-member sending hundreds of requests at once can crowd out providers, and
  adding 500 providers at once stalled revocation processing for about a minute.
- Review fix: the update queue holds at most 1024 requests. Tokens are verified and each user limited before a request
  may take a place, so unauthenticated and over-limit requests never wait there. Verifications in progress are capped
  too.
- Hosted mode (`H4_ENV=hosted`, not deployed): certificate-checked TLS to PostgreSQL and the issuer, Redis by URL, and
  plain HTTP for a TLS-terminating proxy. The TLS provider is now `aws-lc-rs`, because rustls deprecated `ring`.
  Checked locally by `scripts/test-ingestion.mjs` with a TLS database, an HTTPS issuer and TCP Redis.
- Review fixes for hosted mode: idle and half-sent connections are closed after 125 seconds; a plain `redis://` host
  must start with a letter (a hex number reached a public address); a `rediss://` URL may not carry a fragment; every
  certificate in the issuer CA file is trusted, not only the first. Tests now cover `sslmode=disable`, an untrusted
  issuer and a wrong database host name, and concurrent end-to-end runs take turns changing the test cluster's TLS.
  The idle limit was checked locally with a 3 second value; no automated test waits out 125 seconds.
- Token verification now uses `aws-lc-rs`, which removes the `rsa` crate and its timing advisory (H4 only ever
  verified with public keys, which the advisory does not affect). CI now audits Rust dependencies as well as Python.
- Authorization migration promoted from `supabase/proposed/` to `supabase/migrations/` (reapplicable, with rollback and
  proposal page). Local: database tests on PostgreSQL 17 passed (135); not yet applied to a hosted database here.
- Review fix before applying it: a product backend could run SQL as the migration owner, by creating temporary types
  named `jsonb` or `uuid` that the definer trigger picked up. The trigger now names `pg_catalog` types; a test runs
  that attack and failed before the change.
- Container image for hosted mode (`Dockerfile`), carrying the public Supabase database certificate authority.
  Built locally; not yet deployed.
- Client package: `node scripts/pack-sdk.mjs <version>` builds one installable tarball of the TypeScript SDK and
  contract, and the SDK README states the 30 second reporting requirement. Local: installed into an empty project,
  imported and type-checked. Not yet attached to a release.
- Hosted setup written down (`docs/operations/hosted.md`) with a check script (`scripts/smoke-hosted.mjs`).
  Evidence, 2027-01-02: server on a development machine against the hosted H4 test Supabase project (authorization
  migration applied there, synthetic user), local Redis: sign-in, update, nearby, outside coverage and sign-out passed.
- Deployed for testing, 2027-01-02: Render free web service and Key Value (Virginia) against the H4 test Supabase
  project. `scripts/smoke-hosted.mjs` passed there. `scripts/load-hosted.mjs`, one update per provider per 4 seconds and
  a search for all of them every 5: 50 providers, 1,483 updates all accepted (p95 57 ms); 500 providers for 180 seconds
  on an already-running instance, 21,898 updates accepted and one network error (p95 262 ms), 36 searches all answered
  with 500 providers (p95 103 ms). Synthetic users and positions from one machine, not a pilot.
- The same 500-provider run that met a free instance waking from sleep refused 414 updates and 11 of 23 searches with
  503: a restart makes search unavailable for up to a minute. Adding 450 providers at once did not stall revocation
  there (1,350 queued changes cleared within 8 seconds).
- Not covered: paid instances, restarts under load, more than one instance, B-hive and Recon's own database writes.

## Unreleased
