<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/h4-logo-inverse.svg">
  <img src="assets/brand/h4-logo.svg" alt="H4" width="220">
</picture>

# H4

**Location-aware operations infrastructure for marketplaces.**

H4 is product-neutral infrastructure that turns geographic observations into operational decisions: where providers are,
whether they are available, and which are nearby. Products built on it own their customers, catalog, qualifications,
prices, payment policies and job finances.

> **Status: early development. Not production-ready and not deployed.** What exists runs locally with synthetic data:
> geography, Redis availability, market coverage on PostGIS, candidate ranking, authenticated location ingestion and a
> "who is nearby?" route for product backends, plus a TypeScript SDK. Dispatch, routing, intelligence and the console
> are not implemented. Never send it real location data.

## Platform

| Pillar | Responsibility |
| --- | --- |
| Geography | Validated coordinates, H3-compatible indexing, coverage and precise spatial queries. |
| Live availability | Fresh, authenticated observations, provider capacity, expiry and recovery. |
| Matching and dispatch | Product-scoped eligibility, deterministic ranking and safe assignment lifecycles. |
| Routing | Provider-neutral road routing, distance and ETA with explicit failure states. |
| Marketplace intelligence | Aggregated demand, supply, coverage and economic inputs. |
| Trust and privacy | Membership, authorization, product isolation and privacy-preserving location handling. |

H4 does not replace the H3 geographic standard. H3O is the Rust-native H3-compatible dependency candidate; it must be
verified against authoritative reference fixtures. Cell indexes are not exact boundaries or road distances.

Two product namespaces, `bhive` and `recon`, are built into the routes, database schemas and roles today. Making the set
of products configurable is not done.

## Layout

```text
apps/
  server/          Local HTTPS ingestion and nearby search (disabled by default)
  cli/             TypeScript CLI
  console/         Operations console (planned)
crates/            Rust domain modules and integration adapters
packages/          Contracts, SDK and testkit
supabase/          SQL migrations, rollbacks and proposed migrations
src/h4/            Earlier Python implementation, kept as a behavioral reference
tests/             Python reference tests and database checks
docs/              Specifications, architecture and operations
```

A directory holding only a README marks a planned boundary, not an implemented package.

## Start developing

Use Linux or WSL with Git, a C linker, Rust 1.101.0, Node 26.15.1 and pnpm 12.31.0. Integration tests also need Docker
with Compose, `redis-server`, `redis-cli` and `openssl`.

```bash
pnpm install --frozen-lockfile
pnpm run check
pnpm run test
pnpm run build

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
docker compose -f docker/compose.dev.yml up -d --wait postgres
cargo test --locked --workspace -- --include-ignored
```

See [local development](docs/operations/local-development.md), the [server](apps/server/README.md) and the
[SDK](packages/sdk/README.md).

## Documentation

| Reference | Purpose |
| --- | --- |
| [Platform specification](docs/specs/h4-v2-platform.md) | Six pillars, scope and acceptance criteria |
| [Design decisions](docs/design-decisions.md) | Behavior, privacy and location choices |
| [Repository architecture](docs/architecture/repository.md) | Boundaries and migration strategy |
| [Local development](docs/operations/local-development.md) | Toolchain setup and verification |
| [CI](docs/operations/ci-v2.md) | What pull requests must pass |
| [Contributing](CONTRIBUTING.md) | How to propose a change |
| [Security](SECURITY.md) | How to report a vulnerability |

### Earlier Python API (local only)

The Python implementation is **not production ready** and is kept only as a behavioral reference. After
`uv sync --locked --extra dev`:

```bash
H4_ENV=local H4_ENABLE_DEV_API=1 uvicorn h4.api:app --no-access-log
```

The nearby endpoint accepts `POST` with a JSON body; coordinate data never belongs in URLs. The Redis adapter is used
when configured; otherwise it uses an in-memory store. See the [geospatial contracts](docs/geo-contracts.md).

## Licence

Copyright 2026-2027 HexOrigins.

H4 is free software under the [GNU Affero General Public License, version 3 only](LICENSE) (`AGPL-3.0-only`). If you
run a modified version as a network service, section 13 requires you to offer its users the corresponding source. It
comes with no warranty. Third-party components keep their own licences; see [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES.md).
