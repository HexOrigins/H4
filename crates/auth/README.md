# Provider authorization

`Verifier` checks a Supabase Auth access token against a published key set. It accepts ES256 and RS256 with a known
key ID, and requires a matching issuer and audience, subject, session ID, expiry and the `authenticated` role.
Not-before is enforced when present. Anonymous users are refused. A symmetric, private or malformed key rejects
the whole key set.

A verified token carries no permission by itself. `authorize` grants it only for exactly one membership that is
active, a provider, on duty, consented, unexpired and with free capacity. The server reads that membership from
PostgreSQL on every request; it never comes from the request.

The tests generate disposable keys. No hosted issuer or database takes part.
