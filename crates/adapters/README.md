# Redis provider availability

LiveStore is a blocking internal adapter for a dedicated, standalone Redis
instance. Use synthetic data only. The caller must supply authenticated product
and provider context and trusted free capacity. Zero withdraws availability
and retains only the ordering timestamp. A heartbeat does not reserve a job.

Use one TTL per Redis instance, 1 to 3600 seconds. The observation policy
limits availability to 60 seconds even with a longer TTL. Redis rejects future
timestamps and observations before the product's current Redis session.
A failed connection is dropped and replaced, and a command whose connection drops is sent once more. A timeout is
not retried. A changed Redis run ID invalidates the search index. Search is unavailable for one availability window
after the index is created, including on an empty Redis, and again after `keep_alive` has not succeeded for half that long, so providers must report at least that often.
A caller of `LiveStore` must run `keep_alive` about once a second while updates can be authorized, as the server does.
Keep persistence off. Eviction must be off (`noeviction`); connecting fails otherwise. Snapshots can retain private data
even though restored records cannot grant availability.

The product index contains IDs and expiry times only. Lua reads up to 2,000
active candidates atomically. Rust checks spherical distance and sorts by
distance then ID. More candidates cause TooManyCandidates, never a partial
answer. Search returns at most 500 providers and reports truncation. These
are local bounds, not measured capacity. Treat errors as unknown availability.
The adapter preserves the legacy latitude limit of 85.05112878 degrees.

Run `cargo test --locked -p h4-adapters -- --include-ignored` with redis-server
on PATH. Tests start private Unix sockets under target and use synthetic data.
One test explicitly saves and restores a snapshot in its disposable directory.

`nearby_batch` asks about every candidate in one call, which the server answers with one query.

Nearby searches require a server-supplied check for every matching provider key.
Use current membership, duty and consent. Denial omits the provider. A lookup
error fails the whole search. The server's nearby route supplies this check from
PostgreSQL.

# Market coverage

Coverage answers which of one product's markets cover a point, and the WGS84
distance between two points. It calls `h4.markets_covering_point` and
`h4.distance_m`, so PostGIS makes every geometry decision. Each instance sets
that product's runtime role, and row-level security hides other products.

An empty answer means outside every market. CoverageUnavailable means unknown;
never treat it as outside. Area edges are geodesics. The adapter uses no TLS and
sets the role once per session: use a local, direct or session-mode connection.
The server's nearby route uses it to say when a point is outside every market.

`cargo test --locked -p h4-adapters --test coverage -- --ignored` needs the
local PostGIS from `docker/compose.dev.yml`, or H4_TEST_ADMIN_URL.
