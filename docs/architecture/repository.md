# Repository architecture

Draws on patterns from [T3 Code](https://github.com/pingdotgg/t3code) (apps, contracts, focused agent workflow),
[H3O](https://github.com/HydroniumLabs/h3o) (geospatial parity, fuzz and benchmarks),
[Martin](https://github.com/maplibre/martin) (Rust geospatial service and adapters),
[Qdrant](https://github.com/qdrant/qdrant) (modular engine, storage and API) and
[Zed](https://github.com/zed-industries/zed) (scoped instructions). These are design inspirations, not copied source.

Dependencies run one way: core domain types, then pure geo, location, availability, matching, dispatch, routing and
intelligence interfaces, then service assembly in `apps/server`. Persistence and network integrations implement those
interfaces in adapters. No circular dependencies and no product business logic in core. TypeScript packages depend on
generated contracts; the SDK consumes them and the console will use the SDK. The testkit is not a runtime dependency. No
raw internal database contracts are exposed to clients.

Directory READMEs mark intended ownership boundaries; only real crates and packages are listed in manifests. Create a
crate or publishable package when it has real implementation and tests.

`src/h4/`, its tests and the applied migrations remain as behavioral references. Never rewrite applied migrations.
