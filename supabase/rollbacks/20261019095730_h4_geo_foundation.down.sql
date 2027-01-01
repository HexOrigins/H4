-- ROLLBACK for 20261019095730_h4_geo_foundation.sql. NOT part of supabase/migrations (never auto-applied).
-- Contains DROP statements: running it anywhere hosted needs separate, specific approval from a maintainer.
-- No CASCADE on schemas: it fails safely if any other object (e.g. future bhive/recon tables) exists.
-- PostGIS and the `extensions` schema are intentionally kept (shared Supabase infrastructure).
drop function if exists h4.purge_expired_location_events(interval);
drop table if exists h4.geo_location_events;
drop table if exists h4.geo_market_cells;
drop table if exists h4.geo_service_areas;
drop table if exists h4.geo_markets;
drop function if exists h4.geo_markets_validate_timezone();
drop table if exists h4.products;
drop schema if exists h4;
drop schema if exists bhive;
drop schema if exists recon;
drop owned by h4_bhive_runtime, h4_recon_runtime, h4_maintenance, bhive_backend, recon_backend;
drop role if exists h4_bhive_runtime;
drop role if exists h4_recon_runtime;
drop role if exists h4_maintenance;
drop role if exists bhive_backend;
drop role if exists recon_backend;
