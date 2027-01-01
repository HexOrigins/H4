-- Local-only stand-in for roles Supabase provides, so the migration can be tested on plain PostGIS.
do $$ begin
  if not exists (select 1 from pg_roles where rolname = 'anon') then create role anon nologin; end if;
  if not exists (select 1 from pg_roles where rolname = 'authenticated') then create role authenticated nologin; end if;
end $$;

-- Mimic Supabase's global default privileges: objects created by the migration role are granted to API roles
-- unless revoked explicitly. Schema-scoped ALTER DEFAULT PRIVILEGES ... REVOKE does not cancel these.
alter default privileges grant all on tables to anon, authenticated;
alter default privileges grant all on sequences to anon, authenticated;
alter default privileges grant execute on functions to anon, authenticated;
