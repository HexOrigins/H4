-- ROLLBACK for 20261019101446_h4_geo_query_functions.sql. NOT part of supabase/migrations.
-- Contains DROPs: hosted use needs separate, specific approval from a maintainer.
drop function if exists h4.markets_covering_point(text, double precision, double precision);
drop function if exists h4.distance_m(double precision, double precision, double precision, double precision);
