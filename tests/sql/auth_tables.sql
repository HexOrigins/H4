-- The two Supabase Auth tables the authorization migration reads, for disposable databases that have no Auth server.
-- scripts/test-ingestion.mjs runs the same migration against a real one.
create schema if not exists auth;
create table if not exists auth.users (id uuid primary key, deleted_at timestamptz, banned_until timestamptz);
create table if not exists auth.sessions (id uuid primary key, user_id uuid not null, not_after timestamptz);
