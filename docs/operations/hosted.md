# Running H4 hosted

Server variables are listed in the [server README](../../apps/server/README.md#hosted-mode). This page is what the
platform and database need. No credential belongs in this repository.

## Database (Supabase)

1. Apply every file in `supabase/migrations/` in order. The recorded version must match the file name.
2. Create three logins outside migrations, each with its own password:

   | Login | Member of | Options |
   |---|---|---|
   | `h4_server` | `h4_authz` | |
   | `h4_cov_bhive` | `h4_bhive_runtime` | `noinherit` |
   | `h4_cov_recon` | `h4_recon_runtime` | `noinherit` |

3. `alter role <login> set statement_timeout = '2s';` for each. Supabase's pooler drops the limit the server sends
   at startup.
4. Connect through the **session** pooler (port 5432) with user `<login>.<project-ref>`. The direct host is IPv6
   only, and the transaction pooler breaks revocation.
5. Set `H4_DATABASE_CA_FILE=/etc/h4/supabase-root-2021.crt` (in the image).
6. The project must sign tokens with ES256 or RS256, and `H4_AUTH_ISSUER` is `https://<project-ref>.supabase.co/auth/v1`.
7. Each product needs an enabled market and service area, or every search answers `outside_coverage`.

## Render

- Key Value: `maxmemory-policy noeviction`, persistence off. Use its internal `redis://` URL.
- Web service: Docker runtime from this repository, same region, health check path `/healthz`, `H4_PORT=10000`,
  `H4_ENV=hosted`, `H4_ENABLE_INGEST=1`. One instance: request limits are counted per process.
- Free plans suit a test only: the service sleeps when idle, and search is then unavailable until it warms up.

## Check a deployment

`node scripts/smoke-hosted.mjs` signs in one synthetic provider, sends a position, finds it, and signs out. The
variables it needs are at the top of the file. `node scripts/load-hosted.mjs` does the same for many providers.

Deploys and restarts make search answer 503 for up to a minute, and clients should retry.
