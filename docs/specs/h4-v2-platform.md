# H4 v2 — platform specification
Decision date: 2026-12-29. Status: accepted direction; implementation is not production-ready.

## Identity and purpose
H4 is a product-neutral location-aware operations platform. It turns verified geographic observations into operational decisions. Core must not own customer records, product pricing, catalogs, or payment policies. H4 does not replace the H3 standard: H3O is a proposed Rust-native compatible geographic dependency. H3 indexing alone cannot solve eligibility, availability or routing.

## Six pillars and acceptance
| Pillar | Required behavior | Proof |
| --- | --- | --- |
| Geography | Validated coordinates, cell indexing/resolution, precise market and coverage boundaries, radius queries | authoritative fixtures, poles/antimeridian/pentagons, boundary ambiguity and distance parity; no grid-as-road metric |
| Live availability | Authenticated observations, newest-wins handling, freshness/accuracy/TTL, provider capacity, replay rejection and recovery | controlled synthetic updates, duplicate/out-of-order/stale input, isolation, Redis restart forces unknown/unavailable |
| Matching and dispatch | Product-scoped eligible candidates, deterministic ranking, allocation lifecycle, no duplicate assignment; no product billing policies | synthetic providers of differing capabilities, concurrent assignment, idempotent retry, cancellation and timeout |
| Routing | Provider-neutral route/ETA/distance interface; explicit unreachable/error/timeout states | fixture-backed and controlled integration tests; road distance not cell count; no false ETA when provider unavailable |
| Marketplace intelligence | Aggregated demand/availability/coverage and unit-economics inputs, safe rollups, area normalization | synthetic counters, deduplication, no unsupported profit claims, minimum aggregation and data minimization |
| Trust and privacy | Server-derived principal, verified membership, least privilege, product-isolated data, consent, revocation, retention and restricted job tracking | scoped integration tests for allowed/denied requests, no raw location in telemetry or cross-product results, recovery and retention rehearsal |

## Stack and architecture
Rust 1.101 (baseline candidate), Axum/Tokio for runtime once selected and verified; TypeScript/Node 26 for SDK, contracts, console and tooling. H3O candidate geo dependency; compare against reference fixtures. Redis transient live state, PostgreSQL/PostGIS durable data and exact geometry. Retain Supabase Auth and product-scoped roles. Routing via bounded adapters; no provider chosen without evaluation. Docker development and release images; GitHub Actions CI. One modular hosted service first, split only with measured need.

## Interfaces
One canonical OpenAPI/event schema generated from Rust contract types. Version APIs, validate input at runtime, export a generated TypeScript SDK. Product-owned identity and policy enters via verified product context; H4 never assumes a body-supplied product/provider ID is authoritative. Private service-to-service requests first. No public unauthenticated API or vendor-specific lock-in. Observability: request ID, latency, queue health, errors and aggregation only, never raw GPS.

## Build sequence and release gate
1. Baseline and parity inventory; port pure geometry to Rust, compare exact legacy/reference behavior.
2. Product-scoped live location + availability with real disposable Redis and PostGIS.
3. Auth, membership, scoped API and typed SDK. Prove isolation before real locations.
4. Match/dispatch and routing adapters using synthetic product fixtures.
5. Aggregated intelligence, authorized operations console and integration scenarios.
6. Benchmark latency, memory, throughput and recovery against the old baseline. Define measurable SLOs with evidence, not invented estimates.
7. Production readiness: reviews, immutable database history, migration backup/rollback, data retention and operational authorization.

This spec approves no production data, payment activity or migration changes. See docs/architecture/repository.md and docs/operations/ci-v2.md.
