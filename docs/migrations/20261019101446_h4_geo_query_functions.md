# Migration: 20261019101446_h4_geo_query_functions

Depends on `20261019095730_h4_geo_foundation`; apply in order.

- Migration file: `supabase/migrations/20261019101446_h4_geo_query_functions.sql` (66 lines), SHA-256 `cd17ef431fa27dad7b64df1d37a189121148370ca8e5e8842a6d000d93f9dd82`
- Rollback file: `supabase/rollbacks/20261019101446_h4_geo_query_functions.down.sql`, SHA-256 `eb66a13112b2eb7b813b0a02df6ff853a6b6e9cb544f4a74c06411b623050c1c`
- Changes: two functions in schema `h4`: `markets_covering_point(text, float8, float8)` and `distance_m(float8 x4)`. SECURITY INVOKER, STRICT, empty search_path,
  input range checks. EXECUTE granted to `h4_bhive_runtime` and `h4_recon_runtime` only; revoked from PUBLIC, `anon`, `authenticated` (role-existence guarded).
  Because they are SECURITY INVOKER, row-level security applies: a runtime role can only resolve its own product's markets, whatever product it passes in (tested).
- Changes nothing else: no tables, data, roles or existing objects.
- Risks: invoker rights require the table grants and policies from the first migration; geodesic-edge behavior is documented in `docs/geo-contracts.md`.
- Rollback: drops the two functions only; review before use because it contains DROP.
