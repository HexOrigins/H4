# Redis live location store, Python reference (tested locally against Redis 7.4.11, not deployed)

Redis holds **ephemeral** current positions. It is a rebuildable cache: never durable truth, never financial truth,
never exposed beyond localhost in development. The Rust adapter is described in
[`crates/adapters`](../crates/adapters/README.md).

## Keys (per product; braces are a cluster hash tag so a product's keys share a slot)
| Key | Type | Purpose |
|---|---|---|
| `{ns}:{PRODUCT}:geo` | GEO sorted set | candidate discovery only |
| `{ns}:{PRODUCT}:p:<provider_id>` | hash, PEXPIRE ttl | raw lat/lng, observed ms, accuracy, H3 cell, server heartbeat ms |
| `{ns}:{PRODUCT}:exp` | sorted set | provider -> expiry ms, for bounded stale-member cleanup |

Products never share a key, so the same `provider_id` in BHIVE and RECON is two unrelated entries.

## Operations
- **update** (one Lua script, atomic): rejects observations already older than the TTL (`-1`), rejects ones not newer than the
  stored observation (`0`, equal included), otherwise writes hash + TTL + GEO member + expiry score (`1`). Redis `TIME`, not the
  client clock, stamps the heartbeat/expiry. Concurrent writers converge on the newest observation.
- **nearby**: `GEOSEARCH` (radius, ascending) for candidates, then per hit: the hash must exist, the observation must not be in the
  future or older than the TTL, and the **exact** distance recomputed from the *raw* coordinates in the hash must be within the
  radius. Results are raw GPS (never GEO-quantized or cell centers), sorted by distance, capped at `max_results` (500).
- **ghost members**: expiring a hash does not remove its GEO member (verified). Queries ignore ghosts and prune them with an atomic
  script (existence check and `ZREM` in one step, so a provider that just heartbeated is never dropped). `cleanup_expired(product,
  limit)` removes expired members in bounded batches and is safe for a periodic worker.
- **failure**: Redis unreachable -> `LocationStoreUnavailable` (callers must treat as "no providers known"). Missing `H4_REDIS_URL`
  -> error; there is no silent in-memory fallback. After a flush or restart, no provider is returned until a fresh heartbeat.

## Behaviors added after review
- `apply()` returns an outcome (`accepted`, `not_newer`, `expired`); `update()` is `apply() == accepted`. `search()` returns providers plus a `truncated` flag
  (more than `max_results` matched); `nearby()` is the providers only.
- A corrupt record (non-numeric or out-of-range fields) is skipped and counted (`corrupt_live_rows`, count only, no values) so one bad hash cannot fail every query.
- Pruning ghosts is best-effort after the answer is computed; a prune failure is logged (`prune_failed`) and does not turn a correct answer into an error.
- The memory store enforces the same latitude limit and exposes the same `apply`/`search` contract, so local runs cannot accept data Redis would reject.
  (Memory `apply` never returns `expired`: freshness is evaluated at query time with an injectable `now`.)

## Limits and decisions
- Redis GEO accepts latitudes within +/-85.05112878 only; beyond that `UnsupportedLatitude` is raised (stricter than the +/-90 models).
- TTL 1..3600 s (default 60). Observation accuracy and age policy live in `geo/validation.py` and are applied before the store at the API.
- Scripts are registered per client and reload automatically after a Redis restart (tested with a real container restart).
- Redis persistence is disabled in the dev compose file on purpose. A production persistence/HA policy is undecided.
- Distance is H3's spherical great-circle; PostGIS spheroid remains authoritative (up to 0.56 % apart, see `geo-contracts.md`).

## Verified (local, 29 Redis tests)
Newest-wins ordering; equal timestamps; 200 shuffled concurrent writers over 4 clients; 50 simultaneous equal timestamps -> exactly one
accepted; same provider ID in both products; movement relocates the index entry; TTL expiry hides providers and ghosts are pruned;
bounded cleanup is product-isolated and spares a provider that heartbeated; flushed state; unreachable Redis fails closed; real container
restart loses state then recovers; 100-provider simulation (50 per product, 5 moves each, 600 updates) matches a brute-force oracle and
the in-memory store at radii 3/10/25 km.
Mutation checks (each failed the suite as intended): no compare-and-update, equal timestamps accepted, shared GEO key, ghost pruning
off, expiry index never advancing.

## Not verified
Redis Cluster behaviour (hash tags are designed in but untested), load/latency (no benchmark was run; the simulation proves correctness
at 100 providers, not capacity), multi-process worker restarts, TLS/ACL configuration, memory growth under churn.
