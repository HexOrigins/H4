# Changelog

New entries go at the end, under `Unreleased`. Nothing listed here is production-ready or deployed.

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

## Unreleased

- Product-scoped candidate filtering and ranking (`h4-matching`).
- Versioned API contract in Rust, generated TypeScript types and an SDK.
- Market coverage and WGS84 distance from Rust on PostGIS.
- `POST /v1/{product}/providers/nearby` for product backends. Location routes refuse a body sent as a bare JSON array.
- Licensed under AGPL-3.0-only and prepared for public development.
