-- H4 geo query functions: authoritative service-area containment and exact spheroid distance (PostGIS).
-- Additive; depends on 20261019095730_h4_geo_foundation. SECURITY INVOKER: callers need table grants and RLS applies,
-- so a product's runtime role can only ever resolve its own product's markets, whatever product it passes in.
-- H3 is only a candidate-pruning index in the application; boundary and distance decisions are made here.

-- Enabled markets of one product whose enabled service area covers the point. st_covers includes the boundary
-- and vertices, so a point exactly on an edge is covered. Returns no rows when the point is outside every market.
create or replace function h4.markets_covering_point(p_product text, p_lat double precision, p_lng double precision)
returns table (market_id text)
language plpgsql
stable
strict
parallel safe
set search_path = ''
as $$
begin
  if p_lat not between -90 and 90 or p_lng not between -180 and 180 then
    raise exception 'coordinates out of range' using errcode = '22003';
  end if;
  return query
    select distinct a.market_id
    from h4.geo_service_areas a
    join h4.geo_markets m on m.product_id = a.product_id and m.id = a.market_id
    where a.product_id = p_product
      and a.enabled
      and m.enabled
      and extensions.st_covers(a.area, extensions.st_point(p_lng, p_lat, 4326)::extensions.geography);
end;
$$;

-- Exact WGS84 spheroid distance in meters between two points (final radius decisions use this, not H3).
create or replace function h4.distance_m(p_lat1 double precision, p_lng1 double precision,
                                         p_lat2 double precision, p_lng2 double precision)
returns double precision
language plpgsql
immutable
strict
parallel safe
set search_path = ''
as $$
begin
  if p_lat1 not between -90 and 90 or p_lat2 not between -90 and 90
     or p_lng1 not between -180 and 180 or p_lng2 not between -180 and 180 then
    raise exception 'coordinates out of range' using errcode = '22003';
  end if;
  return extensions.st_distance(
    extensions.st_point(p_lng1, p_lat1, 4326)::extensions.geography,
    extensions.st_point(p_lng2, p_lat2, 4326)::extensions.geography);
end;
$$;

revoke all on function h4.markets_covering_point(text, double precision, double precision) from public;
revoke all on function h4.distance_m(double precision, double precision, double precision, double precision) from public;
-- anon/authenticated exist on Supabase only; guard so the same migration also applies to plain PostgreSQL.
do $$
declare r text;
begin
  foreach r in array array['anon', 'authenticated'] loop
    if exists (select 1 from pg_roles where rolname = r) then
      execute format('revoke all on function h4.markets_covering_point(text, double precision, double precision) from %I', r);
      execute format('revoke all on function h4.distance_m(double precision, double precision, double precision, double precision) from %I', r);
    end if;
  end loop;
end $$;
grant execute on function h4.markets_covering_point(text, double precision, double precision) to h4_bhive_runtime, h4_recon_runtime;
grant execute on function h4.distance_m(double precision, double precision, double precision, double precision) to h4_bhive_runtime, h4_recon_runtime;
