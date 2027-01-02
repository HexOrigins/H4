# The H4 server in hosted mode. See apps/server/README.md for the variables it needs.
FROM rust:1.101-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY apps ./apps
COPY crates ./crates
RUN cargo build --locked --release -p h4-server

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN useradd --system --uid 10001 h4
COPY --from=build /src/target/release/h4-server /usr/local/bin/h4-server
# Public certificate of the authority that signs Supabase databases: H4_DATABASE_CA_FILE=/etc/h4/supabase-root-2021.crt
COPY deploy/supabase-root-2021.crt /etc/h4/supabase-root-2021.crt
USER h4
ENTRYPOINT ["h4-server"]
