# ADR 0002: Rust and TypeScript platform direction

Date: 2026-12-29. Accepted architecture direction; dependency versions remain subject to verified tests.

New server and computational domains use Rust. TypeScript is used for the SDK, console, CLI and engineering tools; SQL
for database migrations. H3O is proposed for H3-compatible indexing after tests. Redis, PostgreSQL/PostGIS and scoped
Supabase identity remain. The earlier Python implementation and tests are kept as a migration reference; no new Python
runtime. One modular deployment first. Do not alter applied database history. See the
[platform specification](../specs/h4-v2-platform.md).
