-- Requires 20261019095730_h4_geo_foundation, 20261019101446_h4_geo_query_functions and Supabase Auth's auth schema.
-- Product-owned provider membership, duty and location consent. Each product backend writes its own schema.
-- H4's login role joins h4_authz, which can run four narrow functions and read no table. Additive only.

do $$
begin
  if not exists (select 1 from pg_roles where rolname = 'h4_authz') then
    create role h4_authz nologin noinherit;
  end if;
end $$;

-- Providers the server must re-check. Private: only the two definer functions below read or clear it. The
-- NOTIFY carries no payload because any database login may LISTEN.
create table if not exists h4.provider_changes (
  id bigint generated always as identity primary key,
  product text not null,
  provider_ref text not null
);
alter table h4.provider_changes enable row level security;
revoke all on h4.provider_changes from public;

do $$
declare s text; t text;
begin
  foreach s in array array['bhive', 'recon'] loop
    execute format($t$
      create table if not exists %I.h4_providers (
        user_id uuid primary key,
        provider_ref text not null unique check (provider_ref ~ '^[A-Za-z0-9._:-]{1,128}$'),
        role text not null default 'provider' check (role in ('provider', 'staff')),
        status text not null default 'active' check (status in ('active', 'suspended', 'removed')),
        capacity integer not null default 1 check (capacity between 0 and 65535),
        updated_at timestamptz not null default now()
      )$t$, s);
    execute format($t$
      create table if not exists %1$I.h4_duty_sessions (
        id bigint generated always as identity primary key,
        user_id uuid not null references %1$I.h4_providers (user_id) on delete cascade,
        started_at timestamptz not null default now(),
        ends_at timestamptz not null,
        ended_at timestamptz,
        check (ends_at > started_at and ends_at <= started_at + interval '24 hours')
      )$t$, s);
    execute format($t$
      create table if not exists %1$I.h4_location_consents (
        id bigint generated always as identity primary key,
        user_id uuid not null references %1$I.h4_providers (user_id) on delete cascade,
        policy_version text not null check (length(policy_version) between 1 and 64),
        granted_at timestamptz not null default now(),
        expires_at timestamptz not null,
        revoked_at timestamptz,
        check (expires_at > granted_at)
      )$t$, s);
    -- Serves "the newest row for this user" without walking every other user's history.
    execute format('create index if not exists h4_duty_sessions_user_id_id_idx on %I.h4_duty_sessions (user_id, id desc)', s);
    execute format('create index if not exists h4_location_consents_user_id_id_idx on %I.h4_location_consents (user_id, id desc)', s);
    foreach t in array array['h4_providers', 'h4_duty_sessions', 'h4_location_consents'] loop
      execute format('alter table %I.%I enable row level security', s, t);
      if not exists (select 1 from pg_policies p
                     where p.schemaname = s and p.tablename = t and p.policyname = t || '_owner_backend') then
        execute format('create policy %I on %I.%I to %I using (true) with check (true)',
                       t || '_owner_backend', s, t, s || '_backend');
      end if;
      execute format('revoke all on %I.%I from public', s, t);
      -- No DELETE: consent and duty history are ended or revoked, not erased, by the product backend.
      execute format('grant select, insert, update on %I.%I to %I', s, t, s || '_backend');
    end loop;
  end loop;
end $$;

-- Private: one row per membership in either product. No role is granted this view.
create or replace view h4.provider_state as
  select 'BHIVE'::text as product, p.user_id, p.provider_ref, p.role, p.status = 'active' as active, p.capacity,
    (select case when d.ended_at is null and d.started_at <= now() and d.ends_at > now() then d.ends_at end
      from bhive.h4_duty_sessions d where d.user_id = p.user_id order by d.id desc limit 1) as duty_until,
    (select case when c.revoked_at is null and c.granted_at <= now() and c.expires_at > now() then c.expires_at end
      from bhive.h4_location_consents c where c.user_id = p.user_id order by c.id desc limit 1) as consent_until
  from bhive.h4_providers p
  union all
  select 'RECON', p.user_id, p.provider_ref, p.role, p.status = 'active', p.capacity,
    (select case when d.ended_at is null and d.started_at <= now() and d.ends_at > now() then d.ends_at end
      from recon.h4_duty_sessions d where d.user_id = p.user_id order by d.id desc limit 1),
    (select case when c.revoked_at is null and c.granted_at <= now() and c.expires_at > now() then c.expires_at end
      from recon.h4_location_consents c where c.user_id = p.user_id order by c.id desc limit 1)
  from recon.h4_providers p;
revoke all on h4.provider_state from public;

-- Queues the affected user's membership in the changed product only; the other product is unaffected. A deleted
-- or renamed membership is queued under its old reference too.
-- Type names in these functions are schema-qualified: an empty search_path does not stop a caller's temporary
-- schema from supplying a type, whose check would then run as the function's owner.
create or replace function h4.queue_provider_change()
returns trigger
language plpgsql
security definer
set search_path = ''
as $$
declare
  old_row pg_catalog.jsonb := case when tg_op <> 'INSERT' then to_jsonb(old) end;
  new_row pg_catalog.jsonb := case when tg_op <> 'DELETE' then to_jsonb(new) end;
begin
  insert into h4.provider_changes (product, provider_ref)
    select s.product, s.provider_ref from h4.provider_state s
      where s.product = upper(tg_table_schema)
        and s.user_id in ((old_row->>'user_id')::pg_catalog.uuid, (new_row->>'user_id')::pg_catalog.uuid)
    union
    select upper(tg_table_schema), old_row->>'provider_ref' where old_row ? 'provider_ref';
  notify h4_provider_changed;
  return null;
end;
$$;
revoke all on function h4.queue_provider_change() from public;

do $$
declare s text; t text;
begin
  foreach s in array array['bhive', 'recon'] loop
    foreach t in array array['h4_providers', 'h4_duty_sessions', 'h4_location_consents'] loop
      execute format('create or replace trigger %I after insert or update or delete on %I.%I '
                     'for each row execute function h4.queue_provider_change()', t || '_queue', s, t);
    end loop;
  end loop;
end $$;

create or replace function h4.ack_provider_changes(p_ids bigint[])
returns void
language sql
security definer
set search_path = ''
as $$ delete from h4.provider_changes c where c.id = any(p_ids) $$;

-- A signed-in user's membership in one product. No rows unless that exact Supabase Auth session is still live, so
-- sign-out, ban and deletion take effect on the next request even though the access token has not expired.
create or replace function h4.session_memberships(p_product text, p_user uuid, p_session uuid)
returns table (product text, provider_ref text, role text, active boolean, on_duty boolean, consent boolean,
               capacity integer, valid_until bigint)
language sql
stable
security definer
set search_path = ''
as $$
  select s.product, s.provider_ref, s.role, s.active, s.duty_until is not null, s.consent_until is not null,
    s.capacity,
    -- least() ignores nulls; the booleans above already deny a missing duty or consent.
    coalesce(floor(extract(epoch from least(s.duty_until, s.consent_until, a.not_after)))::bigint, 0)
  from h4.provider_state s
  join auth.users u on u.id = s.user_id and u.deleted_at is null and (u.banned_until is null or u.banned_until <= now())
  join auth.sessions a on a.user_id = s.user_id and a.id = p_session and (a.not_after is null or a.not_after > now())
  where s.product = p_product and s.user_id = p_user
$$;

-- Whether a stored position may still be kept and shown.
create or replace function h4.provider_visible(p_product text, p_provider_ref text)
returns boolean
language sql
stable
security definer
set search_path = ''
as $$
  select exists (
    select 1 from h4.provider_state s
    join auth.users u on u.id = s.user_id and u.deleted_at is null and (u.banned_until is null or u.banned_until <= now())
    where s.product = p_product and s.provider_ref = p_provider_ref
      and s.role = 'provider' and s.active and s.capacity > 0
      and s.duty_until is not null and s.consent_until is not null
      and exists (select 1 from auth.sessions a
                  where a.user_id = s.user_id and (a.not_after is null or a.not_after > now()))
  )
$$;

-- Queued changes with the current answer for each, so a backlog costs one round trip per batch. At-least-once:
-- the server acknowledges a change only after acting on it.
create or replace function h4.pending_provider_changes()
returns table (id bigint, product text, provider_ref text, visible boolean)
language sql
stable
security definer
set search_path = ''
as $$
  select c.id, c.product, c.provider_ref, h4.provider_visible(c.product, c.provider_ref)
  from h4.provider_changes c order by c.id limit 500
$$;

revoke all on function h4.session_memberships(text, uuid, uuid) from public;
revoke all on function h4.provider_visible(text, text) from public;
grant usage on schema h4 to h4_authz;
grant execute on function h4.session_memberships(text, uuid, uuid) to h4_authz;
grant execute on function h4.provider_visible(text, text) to h4_authz;
revoke all on function h4.pending_provider_changes() from public;
revoke all on function h4.ack_provider_changes(bigint[]) from public;
grant execute on function h4.pending_provider_changes() to h4_authz;
grant execute on function h4.ack_provider_changes(bigint[]) to h4_authz;

-- Supabase grants new objects to API roles by default; remove that from everything created here.
do $$
declare r text; o text;
begin
  foreach r in array array['anon', 'authenticated'] loop
    if exists (select 1 from pg_roles where rolname = r) then
      foreach o in array array[
        'bhive.h4_providers', 'bhive.h4_duty_sessions', 'bhive.h4_location_consents',
        'recon.h4_providers', 'recon.h4_duty_sessions', 'recon.h4_location_consents', 'h4.provider_state', 'h4.provider_changes'
      ] loop
        execute format('revoke all on %s from %I', o, r);
      end loop;
      execute format('revoke all on function h4.session_memberships(text, uuid, uuid) from %I', r);
      execute format('revoke all on function h4.provider_visible(text, text) from %I', r);
      execute format('revoke all on function h4.queue_provider_change() from %I', r);
      execute format('revoke all on function h4.pending_provider_changes() from %I', r);
      execute format('revoke all on function h4.ack_provider_changes(bigint[]) from %I', r);
    end if;
  end loop;
end $$;
