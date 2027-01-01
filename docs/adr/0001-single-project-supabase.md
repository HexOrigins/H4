# ADR 0001: One Supabase development project with a schema per product

Status: proposed.

## Decision
One Supabase development project holds the application schemas `h4`, `bhive`, `recon` and the shared Supabase-managed
`auth`. Application schemas are **not** exposed through the Data API; all access goes through an authenticated backend.

## Isolation strategy
- Composite `(product_id, provider_ref)` keys; product derived from verified server-side membership.
- One least-privilege database role per schema; no grants to `anon`/`authenticated`; default privileges revoked.
  Service-role keys stay server-side only and are never shipped to clients.
- RLS as defense in depth wherever a schema is ever exposed.
- PostGIS installed in the `extensions` schema; geometry types fully qualified.

## Trade-offs
+ One project to operate, shared auth identity, no cross-database joins or distributed transactions.
- A grant mistake crosses product boundaries; shared backups, quotas, blast radius and compute (live GPS stays in Redis,
  not Postgres).

## Escape hatch
Schemas map one-to-one to future projects. Because no cross-schema foreign keys or joins are allowed, a product schema
can be moved to its own project and H4 called over its contract. H4 never holds product financial truth or profiles.
