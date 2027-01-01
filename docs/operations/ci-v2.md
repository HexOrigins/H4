# CI

[`ci.yml`](../../.github/workflows/ci.yml) runs on pull requests into `main` and pushes to `main`. The `CI gate` job
fails unless every other job succeeded; skipped or cancelled counts as failure.

It covers Ruff, Pyright, the Python reference tests, PostGIS and Redis integration, migration apply/rollback/reapply,
product isolation, Rust format/lint/tests with the end-to-end authorization test, TypeScript checks, tests and build,
a dependency vulnerability audit, a secret scan and workflow lint.

Pull requests from forks are untrusted. Keep these rules, enforced by `tests/test_workflows.py`:

- no secrets and no hosted services anywhere in a workflow;
- `pull_request`, never `pull_request_target`;
- read-only token, actions pinned to full commit SHAs, checkouts without persisted credentials, timeouts on every job;
- databases are throwaway local containers pinned by digest.

Not yet covered: dependency licence checks, load and recovery benchmarks, and release automation.
