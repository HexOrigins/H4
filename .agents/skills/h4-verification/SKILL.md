---
name: h4-verification
description: Run targeted checks, real scenarios, review and prepare evidence for CI.
---
# h4-verification

Run local Rust format/lint/check/test and TS checks for changed scope; run real disposable integration where needed. Never claim skipped or mock checks as live proof. Compare old behavior; verify failure before and pass afterward where practical. Use bounded fuzz and load tests, record runtime, hardware, counts, p95 and memory only as measured. Independent reviewer checks exact revision and trust boundaries. Log changelog, no remote release unless a maintainer approves. Never run a contributor's code before a maintainer has reviewed it.
