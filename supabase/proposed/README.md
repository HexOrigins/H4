# Proposed migrations

Not ready for any hosted database. The checksum guards cover only `supabase/migrations/`. Promoting a file there needs
a maintainer's review, a rollback file and a proposal page in `docs/migrations/` in the same change.

`node scripts/test-ingestion.mjs` applies, rolls back and reapplies these against a disposable local database.
