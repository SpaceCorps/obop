# Spec: wasm-spike

Status: Draft
Owner (intent): Mikael · Last updated: 2026-12-26
Related: [decisions](decisions.md) · [brownfield context](brownfield-context.md)

## Problem

obop's command layer should run in the browser (compiled to WebAssembly) so that VenueDesk can offer a zero-cost demo where the visitor's browser does all the work. Before committing to that build, we need to know whether it is feasible and what it costs. This spike answers that question.

## Scope

| | |
|---|---|
| **In scope** | 1. Feature-gate PostgreSQL (and its deps: tokio, rustls, webpki-roots) across the kernel crates that own them (`obop-storage`, `obop-storage-pool`, `obop-storage-modules`) so they compile without postgres. 2. Feature-gate `obop-blob-select` (which brings `obop-blob-gdrive` and `obop-blob-s3`, both using `ureq`) on `obop-commands` behind a `blob` feature so it compiles without them. 3. Feature-gate `obop-media` (image) on `obop-commands` behind a `media` feature so wasm builds can exclude it. 4. Propagate `default-features = false` and forwarding features through every kernel crate on the dependency path: `obop-storage-pool`, `obop-storage-modules`, `obop-storage`, `obop-registry`, `obop-keys`, `obop-blob-route`, `obop-blob-select`, `obop-command-api`, `obop-command-brand`, `obop-command-query`, `obop-command-validation`. 5. Attempt `cargo build --target wasm32-unknown-unknown` on `obop-commands` with those features off. 6. Catalogue every build error with its source crate and a rough fix estimate. 7. Measure the `.wasm` binary size. 8. Confirm the existing server build and test suite still pass. |
| **Out of scope** | Browser demo, SQLite persistence in the browser, wasm package crate, landing page, hosting, role switcher, `obop-auth` changes, `obop-pkg`/`obop-migrate` changes, any runtime testing of the wasm binary, shipping a wasm target in CI. |
| **Actors** | Developer running the spike |
| **Inputs** | The obop workspace on the current `main` branch |
| **Outputs** | 1. Working feature gates across the kernel crate dependency path. 2. A spike report: build result, error catalogue (crate, error, estimated fix), wasm binary size. |
| **Assumptions** | The `wasm32-unknown-unknown` target is installed via `rustup target add`. The spike runs on a developer machine, not in CI. |

## Approach

The spike follows a **bottom-up** strategy: start at the leaf storage crates and work upward one crate at a time, noting what breaks at each level. This avoids the trap of Cargo feature unification silently re-enabling gated dependencies.

1. **`obop-storage-pool`** — gate `postgres`, `tokio`, `tokio-rustls`, `rustls`, `webpki-roots` behind a `postgres` feature (default on).
2. **`obop-storage-modules`** — gate its direct `postgres` dep; depend on `obop-storage-pool` with `default-features = false` and forward a `postgres` feature.
3. **`obop-storage`** — gate its `postgres` dep; depend on pool and modules with `default-features = false` and forward `postgres`.
4. **One crate at a time upward** — `obop-registry`, `obop-keys`, `obop-blob-route`, `obop-blob-select`, `obop-command-api`, `obop-command-brand`, `obop-command-query`, `obop-command-validation`, `obop-commands`. Each gets `default-features = false` on its `obop-storage` (or intermediate) dependency and a forwarding `postgres` feature (default on).
5. **`obop-blob-select`** — gate behind a `blob` feature on `obop-commands` (replaces the previous `blob-gdrive` feature name, since the gate now covers both gdrive and s3).
6. **`obop-media`** — gate behind a `media` feature on `obop-commands`.
7. **wasm build** — `cargo build --target wasm32-unknown-unknown -p obop-commands --no-default-features`.

## Glossary

| Term | Definition |
|---|---|
| Feature gate | A Cargo feature flag that makes a dependency and its code conditional, so the crate builds without it |
| wasm32 | Short for the `wasm32-unknown-unknown` Rust compilation target (WebAssembly, no OS) |
| Server build | The existing `cargo build` and `cargo test --workspace` with default features (all backends enabled) |
| Forwarding feature | A Cargo feature on crate A that, when enabled, enables the same-named feature on crate A's dependency B — necessary because Cargo unifies features across the workspace |

## Functional requirements

- **FR-001** `obop-storage-pool` SHALL have a Cargo feature `postgres` that controls whether `postgres`, `tokio`, `tokio-rustls`, `rustls`, and `webpki-roots` are compiled. The feature SHALL be enabled by default.
- **FR-001a** `obop-storage-modules` SHALL have a Cargo feature `postgres` that controls whether its direct `postgres` dependency and the `postgres` feature of `obop-storage-pool` are compiled. The feature SHALL be enabled by default.
- **FR-001b** `obop-storage` SHALL have a Cargo feature `postgres` that controls whether its `postgres` dependency and the `postgres` features of `obop-storage-pool` and `obop-storage-modules` are compiled, and whether the PostgreSQL backend source modules (`pg*`, `pgpool`, `pool`, `tls`) are compiled. The feature SHALL be enabled by default.
- **FR-002** The `postgres` feature SHALL be enabled by default on every crate that has it, so that every existing dependent crate and the server build are unaffected without any Cargo.toml changes.
- **FR-003** `obop-commands` SHALL have a Cargo feature `blob` that controls whether `obop-blob-select` (and transitively `obop-blob-gdrive` and `obop-blob-s3`) is compiled. It SHALL be enabled by default.
- **FR-003a** `obop-commands` SHALL have a Cargo feature `media` that controls whether `obop-media` is compiled. It SHALL be enabled by default.
- **FR-004** The developer SHALL attempt `cargo build --target wasm32-unknown-unknown -p obop-commands --no-default-features` (or the equivalent feature combination that disables postgres, blob, and media).
- **FR-005** The spike SHALL produce a written list of every remaining build error, grouped by source crate, with a one-line fix estimate for each.
- **FR-006** If the build succeeds (zero errors), the spike SHALL record the `.wasm` file size.
- **FR-007** If the build fails, the spike SHALL still record partial size information if a `.wasm` file is produced, or note that none was produced.
- **FR-008** The spike MAY modify any kernel crate's `Cargo.toml` and source files to add feature gates and forwarding features. Changes outside the kernel crates are limited to workspace-level `[patch]` or target-specific dependency configuration if needed for `getrandom`.
- **FR-009** Every kernel crate on the dependency path between `obop-storage-pool` and `obop-commands` SHALL use `default-features = false` on its `obop-storage` (or intermediate) dependency and forward a `postgres` feature, so that Cargo feature unification does not silently re-enable the gated dependencies.

## Edge cases

- **EC-001** A module in `obop-storage` that is currently unconditionally compiled uses both SQLite and PostgreSQL types (e.g. `spec.rs`, `testing.rs`). The feature gate must handle mixed modules without breaking the SQLite-only build.
- **EC-002** `obop-commands` code that calls blob-select at the type level (trait bounds, function signatures) may fail to compile when the crate is absent. The gate must provide a stub or conditional compilation.
- **EC-003** `obop-blob-s3` depends on `ureq` (HTTP client) and `getrandom` 0.4, same blockers as `obop-blob-gdrive`. Gating `obop-blob-select` covers both.

## Non-functional requirements

- **NFR-001** The server build (`cargo test --workspace` with default features) SHALL pass with no regressions after the feature gate is added.
- **NFR-002** The spike report SHALL be a Markdown file committed to the repository (location decided by the developer).

## Acceptance criteria (EARS)

- **AC-001** WHEN `cargo build -p obop-storage --no-default-features --target wasm32-unknown-unknown` is run, THE SYSTEM SHALL compile `obop-storage` without the PostgreSQL backend (or produce a catalogued list of remaining errors from non-postgres sources).
- **AC-002** WHEN `cargo build -p obop-storage` is run (default features), THE SYSTEM SHALL compile `obop-storage` with the PostgreSQL backend, identically to before the change.
- **AC-003** WHEN `cargo test --workspace` is run (default features), THE SYSTEM SHALL pass with no test regressions compared to the commit before the spike.
- **AC-004** WHEN the wasm32 build of `obop-commands` (with postgres, blob, and media off) succeeds, THE SYSTEM SHALL produce a `.wasm` file whose size is recorded in the spike report.
- **AC-005** IF the wasm32 build of `obop-commands` fails, THEN the spike report SHALL list every error with: source crate, error message summary, and a rough estimate (trivial / small / medium / large) of the fix.
- **AC-006** WHEN `cargo build -p obop-commands` is run (default features), THE SYSTEM SHALL compile with all dependencies, identically to before the change.

## Test outline

| AC | Setup | Action | Expected observable result |
|---|---|---|---|
| AC-001 | `wasm32-unknown-unknown` target installed | `cargo build -p obop-storage --no-default-features --target wasm32-unknown-unknown` | Compiles, or errors are only from non-postgres deps (rusqlite/wasm, getrandom, etc.) |
| AC-002 | None | `cargo build -p obop-storage` | Compiles with no warnings beyond current baseline |
| AC-003 | None | `cargo test --workspace` | Same pass/fail count as before the change |
| AC-004 | wasm32 target installed, postgres+blob+media off | `cargo build -p obop-commands --no-default-features --target wasm32-unknown-unknown` | `.wasm` file exists; size recorded |
| AC-005 | Same as AC-004 | Same as AC-004 | If errors, each one documented in spike report |
| AC-006 | None | `cargo build -p obop-commands` | Compiles identically to before |

## Open questions

- [x] Q-001: Feature name for blob gate on `obop-commands` → **`blob`** (renamed from `blob-gdrive`; now gates `obop-blob-select` which covers both gdrive and s3; decided 2026-12-26, see WS-3)
- [x] Q-002: Feature-gate `obop-media` on `obop-commands` → **yes, include in spike scope** as feature `media` (decided 2026-12-22)
- [ ] Q-003: `getrandom` 0.4 needs the `wasm_js` Cargo feature (not `js` — that was getrandom 0.2) for `wasm32-unknown-unknown`. Should the spike target `wasm32-unknown-unknown` with `wasm_js`, or `wasm32-wasip1` instead? — owner: developer (to discover during spike)
- [x] Q-004: Should `obop-registry` also be feature-gated? → **Yes.** `obop-registry` depends on `obop-storage` and Cargo feature unification means it must use `default-features = false` and forward a `postgres` feature, same as every other crate on the path. (Decided 2026-12-26, see WS-4)
