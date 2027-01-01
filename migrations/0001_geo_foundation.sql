-- H4 development schema. PostgreSQL + PostGIS + H3 cell IDs stored as text.
-- Do not apply to an existing product database without reviewing roles and permissions.
CREATE EXTENSION IF NOT EXISTS postgis;
CREATE SCHEMA IF NOT EXISTS h4_geo;

CREATE TABLE IF NOT EXISTS h4_geo.geo_markets (
  id text PRIMARY KEY,
  product_id text NOT NULL,
  name text NOT NULL,
  timezone text NOT NULL,
  enabled boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (id, product_id)
);

CREATE TABLE IF NOT EXISTS h4_geo.geo_service_areas (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  product_id text NOT NULL,
  market_id text NOT NULL,
  area geography(MultiPolygon,4326) NOT NULL,
  enabled boolean NOT NULL DEFAULT false,
  FOREIGN KEY (market_id, product_id) REFERENCES h4_geo.geo_markets(id, product_id)
);
CREATE INDEX IF NOT EXISTS geo_service_areas_gix ON h4_geo.geo_service_areas USING gist(area);

CREATE TABLE IF NOT EXISTS h4_geo.geo_market_cells (
  product_id text NOT NULL,
  market_id text NOT NULL,
  resolution smallint NOT NULL CHECK (resolution BETWEEN 0 AND 15),
  h3_cell text NOT NULL,
  enabled boolean NOT NULL DEFAULT true,
  PRIMARY KEY (product_id, market_id, resolution, h3_cell),
  FOREIGN KEY (market_id, product_id) REFERENCES h4_geo.geo_markets(id, product_id)
);

CREATE TABLE IF NOT EXISTS h4_geo.geo_location_events (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  product_id text NOT NULL,
  provider_ref text NOT NULL,
  market_id text,
  occurred_at timestamptz NOT NULL,
  recorded_at timestamptz NOT NULL DEFAULT now(),
  location geography(Point,4326) NOT NULL,
  accuracy_m double precision CHECK (accuracy_m BETWEEN 0 AND 10000),
  event_type text NOT NULL CHECK (event_type IN ('session_start','session_end','arrival','departure','safety'))
);
CREATE INDEX IF NOT EXISTS geo_events_product_provider_time_idx
  ON h4_geo.geo_location_events (product_id, provider_ref, occurred_at DESC);
-- Access grants and RLS/service roles must be provisioned explicitly before deployment.
