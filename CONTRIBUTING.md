# Contributing

Read [AGENTS.md](AGENTS.md) and the README of the module you change. It applies to people and coding agents.

- Open a pull request against `main` with one cohesive change, the exact commands you ran and their results, and a
  CHANGELOG.md entry under `Unreleased`.
- Every CI job must pass. A maintainer reviews a change before it is merged or run outside CI.
- Use synthetic data only. Never include real locations, credentials or personal data in code, tests, issues or logs.
- Do not edit an applied migration. Add a new one.
- Document new third-party dependencies and check that their licence is compatible with AGPL-3.0.

Contributions are accepted under the project's licence, [AGPL-3.0-only](LICENSE). By submitting one you confirm you have
the right to do so.

Report security problems privately, as described in [SECURITY.md](SECURITY.md).
