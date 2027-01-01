# Local development

Use a fresh isolated worktree. Never run hosted migration commands in bootstrap.

Required: Linux or WSL, Git, the Rust toolchain in `rust-toolchain.toml`, a C linker, Node 26.15.1 and pnpm 12.31.0.
Integration tests also need Docker with Compose, `redis-server`, `redis-cli` and `openssl`. The Python reference tests
need uv and Python 3.12.

```bash
pnpm install --frozen-lockfile
pnpm run check && pnpm run test && pnpm run build

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
docker compose -f docker/compose.dev.yml up -d --wait
cargo test --locked --workspace -- --include-ignored
node scripts/test-ingestion.mjs

uv sync --locked --extra dev
uv run pytest
docker compose -f docker/compose.dev.yml down -v
```

If you keep toolchains inside the ignored `.tools/` directory, `source scripts/h4-env.sh` activates them in the current
shell. All services are local and use synthetic data only.
