# Security

## Reporting a vulnerability

Report it privately through GitHub security advisories: on the repository's **Security** tab, choose
**Report a vulnerability**. Do not open a public issue or pull request for it. Do not include real location data,
credentials or personal data; reproduce with synthetic fixtures.

H4 is in early development and no version is supported for production use. Fixes land on `main`.

## Design rules

Verified product and provider context, least privilege, location minimization, redaction and retention limits. No public
unauthenticated location APIs. See the [authorization specification](docs/specs/product-authorization.md), the
[ingestion specification](docs/specs/location-ingestion.md) and [AGENTS.md](AGENTS.md).
