# Product authorization and isolation specification

Status: database layer **implemented and tested locally**; membership, duty and consent tested locally against Supabase Auth with the [authorization migration](../../supabase/migrations/20270101000000_h4_provider_authorization.sql).

## 1. Model
One Supabase project, three application schemas (`h4`, `bhive`, `recon`), shared Supabase `auth`. Sharing infrastructure never
means sharing access: an authenticated user is nobody until a **product-owned membership** says what they may do in that product.
Identical IDs in two products (a provider, a market, a job) are unrelated and must never be treated as the same thing.

## 2. Identity to permission chain
`JWT (verified)` -> `sub` -> `product membership (server-side lookup)` -> `product_id + role + provider_ref` -> `database role / RLS`
-> `Redis key namespace`. Each arrow is derived server side; the client contributes only the token and the payload.

## 3. Database roles (implemented; see `supabase/migrations/20261019095730_h4_geo_foundation.sql`)
| Role | Purpose | h4 access |
|---|---|---|
| `h4_bhive_runtime` | H4 runtime for `bhive` | SELECT on h4 tables, INSERT events; RLS limits every row to `BHIVE` |
| `h4_recon_runtime` | H4 runtime for `recon` | same, limited to `RECON` |
| `h4_maintenance` | retention purge only | EXECUTE `h4.purge_expired_location_events`; no table grants |
| `bhive_backend` | owns `bhive` schema access | none on `h4` |
| `recon_backend` | owns `recon` schema access | none on `h4` |

All are NOLOGIN, non-superuser, no BYPASSRLS, not members of anything. A product backend's login role is granted membership in
its own schema role and its own H4 runtime role, never another product's. `anon` and `authenticated` hold no privileges on the three
schemas (revoked explicitly on schemas and objects; tested against Supabase-style default privileges). No runtime role can UPDATE or DELETE; market
configuration is written by the migration owner through reviewed migrations. Application schemas are not exposed through the Data API (tested).

## 4. Row-level security
RLS is enabled on every `h4` table. Each runtime role has `SELECT` policies `USING (product_id = '<its product>')` and, on
`geo_location_events`, an `INSERT` policy `WITH CHECK (product_id = '<its product>')`. There are no unconditional policies
(tested: every policy references `product_id`). Tables are owned by the migration role, which bypasses RLS; no application role
owns a table. Functions `markets_covering_point` and `distance_m` are SECURITY INVOKER, so RLS applies: asking for another
product's markets returns nothing. `purge_expired_location_events` is the only SECURITY DEFINER function, pinned to an empty
search_path and executable only by `h4_maintenance`.

## 5. Redis
Keys are `{ns}:{PRODUCT}:geo|exp|p:<provider>`; the product comes from the verified membership and is part of every key, so one
product's queries cannot address another's data. Redis holds no authorization decisions and is never reachable by clients.

## 6. Application rules (to implement)
- Derive `product_id` once per request from the membership; pass it down as a typed value; never read it from body, query or headers.
- Return the same response for "does not exist" and "not yours" (404) to prevent enumeration across products.
- Service-role keys bypass RLS: server-only, used for narrow admin tasks, never to serve user requests.
- Cross-product features go through explicit contracts between product backends, never through shared tables or joins.
- Every new table in `h4` ships with RLS enabled, product-conditioned policies, explicit grants, and a privilege-matrix test.

## 7. Verification
`tests/integration/test_product_isolation_rls.py` (privilege matrix, per-product visibility, insert checks, no update/delete,
maintenance-only purge, role properties, policy shape), `tests/integration/test_migration_h4_foundation.py`,
`tests/integration/test_postgis_geo.py`, `tests/integration/test_redis_store.py`, `tests/api/test_api_security.py`.
Untested: any hosted behaviour, including real login connections and login-role provisioning. The membership lookup and
definer functions are tested only locally, as the local superuser, against Supabase Auth.
