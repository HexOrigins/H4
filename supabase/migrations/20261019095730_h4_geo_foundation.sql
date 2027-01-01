-- H4 geo foundation: schemas h4 / bhive / recon, PostGIS in `extensions`, H4 geo tables, product-scoped roles.
-- Additive only. No DROP/TRUNCATE. No B-hive or Recon business tables (schemas are created empty).
-- Application schemas are NOT exposed via the Supabase Data API; access is through scoped backend roles.
-- Review before any remote application: requires explicit founder approval naming this migration.

create schema if not exists extensions;
create extension if not exists postgis with schema extensions;

create schema if not exists h4;
create schema if not exists bhive;
create schema if not exists recon;

-- Scoped group roles (NOLOGIN). Login roles and passwords are provisioned out of band, never in git.
--   h4_bhive_runtime / h4_recon_runtime : ordinary H4 runtime, row-limited to ONE product by RLS
--   h4_maintenance                      : may run the retention purge and nothing else
--   bhive_backend / recon_backend       : own their product schema only; no access to h4
-- A product backend's login role is a member of its schema role and its H4 runtime role (e.g. bhive_backend +
-- h4_bhive_runtime). No role holds cross-product access to h4 data; only the migration owner does.
do $$
declare r text;
begin
  foreach r in array array['h4_bhive_runtime', 'h4_recon_runtime', 'h4_maintenance', 'bhive_backend', 'recon_backend'] loop
    if not exists (select 1 from pg_roles where rolname = r) then
      execute format('create role %I nologin noinherit', r);
    end if;
  end loop;
end $$;

-- Remove implicit access. anon/authenticated exist on Supabase; guard so plain Postgres also works.
revoke all on schema h4, bhive, recon from public;
do $$
declare r text; s text;
begin
  foreach r in array array['anon', 'authenticated'] loop
    if exists (select 1 from pg_roles where rolname = r) then
      foreach s in array array['h4', 'bhive', 'recon'] loop
        execute format('revoke all on schema %I from %I', s, r);
        execute format('alter default privileges in schema %I revoke all on tables from %I', s, r);
        execute format('alter default privileges in schema %I revoke all on sequences from %I', s, r);
        execute format('alter default privileges in schema %I revoke all on functions from %I', s, r);
      end loop;
    end if;
  end loop;
end $$;

-- Reference table: known products. IDs match the application enum (BHIVE, RECON).
create table if not exists h4.products (
  product_id text primary key check (product_id ~ '^[A-Z][A-Z0-9_]{1,31}$')
);
insert into h4.products (product_id) values ('BHIVE'), ('RECON') on conflict do nothing;

create table if not exists h4.geo_markets (
  product_id text not null references h4.products (product_id),
  id text not null check (id ~ '^[a-z0-9][a-z0-9_-]{1,63}$'),
  name text not null check (length(name) between 1 and 200),
  timezone text not null check (length(timezone) between 3 and 64),
  enabled boolean not null default false,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  primary key (product_id, id)
);

-- Time zones must be recognized IANA names (exact match against pg_timezone_names). A CHECK constraint cannot query
-- a catalog view, so this is a trigger; it also catches typos such as 'America/New_Yrok' before they reach scheduling code.
create or replace function h4.geo_markets_validate_timezone()
returns trigger
language plpgsql
set search_path = ''
as $$
begin
  if not exists (select 1 from pg_catalog.pg_timezone_names z where z.name = new.timezone) then
    raise exception 'invalid IANA time zone: %', new.timezone using errcode = '22023';
  end if;
  return new;
end;
$$;
do $$
begin
  if not exists (select 1 from pg_trigger where tgname = 'geo_markets_timezone_check'
                 and tgrelid = 'h4.geo_markets'::regclass) then
    create trigger geo_markets_timezone_check
      before insert or update of timezone on h4.geo_markets
      for each row execute function h4.geo_markets_validate_timezone();
  end if;
end $$;

-- Trigger functions cannot be called directly and EXECUTE is only checked when a trigger is created, so PUBLIC needs none.
revoke all on function h4.geo_markets_validate_timezone() from public;

create table if not exists h4.geo_service_areas (
  id bigint generated always as identity primary key,
  product_id text not null,
  market_id text not null,
  area extensions.geography(MultiPolygon, 4326) not null
    check (extensions.st_isvalid(area::extensions.geometry)),
  enabled boolean not null default false,
  created_at timestamptz not null default now(),
  foreign key (product_id, market_id) references h4.geo_markets (product_id, id)
);
create index if not exists geo_service_areas_area_gix on h4.geo_service_areas using gist (area);
create index if not exists geo_service_areas_market_idx on h4.geo_service_areas (product_id, market_id);

-- H3 cell IDs are stored as 15-hex-digit text (index/partition hint only, never a pickup position).
create table if not exists h4.geo_market_cells (
  product_id text not null,
  market_id text not null,
  resolution smallint not null check (resolution between 0 and 15),
  h3_cell text not null check (h3_cell ~ '^[0-9a-f]{15}$'),
  enabled boolean not null default true,
  primary key (product_id, market_id, resolution, h3_cell),
  foreign key (product_id, market_id) references h4.geo_markets (product_id, id)
);
create index if not exists geo_market_cells_lookup_idx on h4.geo_market_cells (product_id, resolution, h3_cell);

-- Selected operational events only. No breadcrumb logging. Retention: recorded_at is indexed so a
-- scheduled purge (default proposal: 30 days) can be added by a reviewed future migration.
create table if not exists h4.geo_location_events (
  id bigint generated always as identity primary key,
  product_id text not null references h4.products (product_id),
  provider_ref text not null check (length(provider_ref) between 1 and 128),
  market_id text,
  occurred_at timestamptz not null,
  recorded_at timestamptz not null default now(),
  location extensions.geography(Point, 4326) not null,
  accuracy_m double precision check (accuracy_m between 0 and 10000),
  event_type text not null
    check (event_type in ('session_start', 'session_end', 'arrival', 'departure', 'safety')),
  foreign key (product_id, market_id) references h4.geo_markets (product_id, id)
);
create index if not exists geo_events_provider_time_idx
  on h4.geo_location_events (product_id, provider_ref, occurred_at desc);
create index if not exists geo_events_market_idx on h4.geo_location_events (product_id, market_id);
create index if not exists geo_events_recorded_at_idx on h4.geo_location_events (recorded_at);

-- Grants: least privilege. No UPDATE/DELETE for any runtime role; no grants to PUBLIC/anon/authenticated.
-- Market/area/cell configuration is written by the migration owner (reviewed migrations), not at runtime.
grant usage on schema extensions to h4_bhive_runtime, h4_recon_runtime, bhive_backend, recon_backend;
grant usage on schema h4 to h4_bhive_runtime, h4_recon_runtime, h4_maintenance;
grant usage on schema bhive to bhive_backend;
grant usage on schema recon to recon_backend;

grant select on h4.products, h4.geo_markets, h4.geo_service_areas, h4.geo_market_cells, h4.geo_location_events
  to h4_bhive_runtime, h4_recon_runtime;
grant insert on h4.geo_location_events to h4_bhive_runtime, h4_recon_runtime;
grant usage on sequence h4.geo_location_events_id_seq to h4_bhive_runtime, h4_recon_runtime;

-- RLS: each runtime role sees and writes only its own product's rows. Tables are owned by the migration role,
-- which bypasses RLS; application roles never own tables.
alter table h4.products enable row level security;
alter table h4.geo_markets enable row level security;
alter table h4.geo_service_areas enable row level security;
alter table h4.geo_market_cells enable row level security;
alter table h4.geo_location_events enable row level security;

do $$
declare t text; pair text[];
begin
  foreach pair slice 1 in array array[array['h4_bhive_runtime', 'BHIVE'], array['h4_recon_runtime', 'RECON']] loop
    foreach t in array array['products', 'geo_markets', 'geo_service_areas', 'geo_market_cells', 'geo_location_events'] loop
      if not exists (select 1 from pg_policies where schemaname = 'h4' and tablename = t
                     and policyname = t || '_select_' || pair[1]) then
        execute format('create policy %I on h4.%I for select to %I using (product_id = %L)',
                       t || '_select_' || pair[1], t, pair[1], pair[2]);
      end if;
    end loop;
    if not exists (select 1 from pg_policies where schemaname = 'h4' and tablename = 'geo_location_events'
                   and policyname = 'geo_location_events_insert_' || pair[1]) then
      execute format('create policy %I on h4.geo_location_events for insert to %I with check (product_id = %L)',
                     'geo_location_events_insert_' || pair[1], pair[1], pair[2]);
    end if;
  end loop;
end $$;

-- Retention: location events older than the window are purged by this function only. Scheduling (e.g. pg_cron)
-- is NOT enabled here; a reviewed future migration or a maintenance job logged in as a member of h4_maintenance calls it.
-- SECURITY DEFINER runs as the migration owner (needed because no role has DELETE); search_path is pinned empty.
-- Only h4_maintenance may execute it: the runtime roles cannot delete events.
create or replace function h4.purge_expired_location_events(retention interval default interval '30 days')
returns bigint
language plpgsql
security definer
set search_path = ''
as $$
declare
  purged bigint;
begin
  if retention < interval '1 day' then
    raise exception 'retention must be at least 1 day';
  end if;
  delete from h4.geo_location_events where recorded_at < now() - retention;
  get diagnostics purged = row_count;
  return purged;
end;
$$;
revoke all on function h4.purge_expired_location_events(interval) from public;
grant execute on function h4.purge_expired_location_events(interval) to h4_maintenance;

-- Ownership: objects are owned by the role that runs the migration (postgres on Supabase). No application
-- role owns schema objects, so application roles cannot alter or drop them.

-- Explicitly strip API roles from the objects created above. Schema-scoped ALTER DEFAULT PRIVILEGES does not
-- cancel global default privileges (Supabase grants new objects to anon/authenticated), so revoke directly.
do $$
declare r text; s text;
begin
  foreach r in array array['anon', 'authenticated'] loop
    if exists (select 1 from pg_roles where rolname = r) then
      foreach s in array array['h4', 'bhive', 'recon'] loop
        execute format('revoke all on all tables in schema %I from %I', s, r);
        execute format('revoke all on all sequences in schema %I from %I', s, r);
        execute format('revoke all on all functions in schema %I from %I', s, r);
      end loop;
    end if;
  end loop;
end $$;
