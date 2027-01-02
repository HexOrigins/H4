# Migration: 20270101000000_h4_provider_authorization

Depends on `20261019095730_h4_geo_foundation` and `20261019101446_h4_geo_query_functions`, and on Supabase Auth's
`auth.users` and `auth.sessions`.

- Migration file: `supabase/migrations/20270101000000_h4_provider_authorization.sql` (213 lines), SHA-256 `07a8c36db6f303b143773044f5c3ba361255b02ced9e551c422a4180bcc243f8`
- Rollback file: `supabase/rollbacks/20270101000000_h4_provider_authorization.down.sql`, SHA-256 `645ddcebf3c0e1d5e57673d4dabd666d822afb92d5603ac9d8e006e532a36f5a`
- Changes: membership, duty and consent tables in `bhive` and `recon`; the change queue `h4.provider_changes`, its
  triggers and the private view `h4.provider_state`; the role `h4_authz` (no login), which may run four functions
  and read no table. The functions are SECURITY DEFINER with an empty search_path. Each product backend may select,
  insert and update its own three tables, not delete.
- Changes nothing existing: no existing table, data, role or grant is altered. Creates no login and holds no password.
  The server's login (a member of `h4_authz`) is created per environment, outside migrations.
- Risks: the definer functions read `auth.users` and `auth.sessions`, so the migration owner must be able to; a change
  by Supabase to those columns would make authorization fail closed.
- Rollback: drops everything above except the cluster-wide role, including consent and duty history. Review before use.
