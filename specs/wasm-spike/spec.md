# Spec: wasm-spike

Status: Draft
Owner (intent): Mikael · Last updated: 2026-12-22
Related: [decisions](decisions.md) · [brownfield context](brownfield-context.md)

## Problem

obop's command layer should run in the browser (compiled to WebAssembly) so that VenueDesk can offer a zero-cost demo where the visitor's browser does all the work. Before committing to that build, we need to know whether it is feasible and what it costs. This spike answers that question.

## Scope

| | |
|---|---|
| **In scope** | 1. Feature-gate PostgreSQL (and its deps: tokio, rustls, webpki-roots) in `obop-storage` so the crate compiles without them. 2. Feature-gate `obop-blob-gdrive` (ureq) on `obop-commands` behind a `blob-gdrive` feature so it compiles without it. 3. Feature-gate `obop-media` (image) on `obop-commands` behind a `media` feature so wasm builds can exclude it. 4. Attempt `cargo build --target wasm32-unknown-unknown` on `obop-commands` with those features off. 5. Catalogue every build error with its source crate and a rough fix estimate. 6. Measure the `.wasm` binary size. 7. Confirm the existing server build and test suite still pass. |
| **Out of scope** | Browser demo, SQLite persistence in the browser, wasm package crate, landing page, hosting, role switcher, `obop-auth` changes, `obop-pkg`/`obop-migrate` changes, any runtime testing of the wasm binary, shipping a wasm target in CI. |
| **Actors** | Developer running the spike |
| **Inputs** | The obop workspace on the current `main` branch |
| **Outputs** | 1. A working feature gate in `obop-storage` and `obop-commands`. 2. A spike report: build result, error catalogue (crate, error, estimated fix), wasm binary size. |
| **Assumptions** | The `wasm32-unknown-unknown` target is installed via `rustup target add`. The spike runs on a developer machine, not in CI. |

## Glossary

| Term | Definition |
|---|---|
| Feature gate | A Cargo feature flag that makes a dependency and its code conditional, so the crate builds without it |
| wasm32 | Short for the `wasm32-unknown-unknown` Rust compilation target (WebAssembly, no OS) |
| Server build | The existing `cargo build` and `cargo test --workspace` with default features (all backends enabled) |

## Functional requirements

- **FR-001** `obop-storage` SHALL have a Cargo feature `postgres` that controls whether the PostgreSQL backend, its dependencies (`postgres`, `tokio`, `tokio-rustls`, `rustls`, `webpki-roots`), and its source modules (`pg*`, `pgpool`, `pool`, `tls`) are compiled.
- **FR-002** The `postgres` feature SHALL be enabled by default, so that every existing dependent crate and the server build are unaffected without any Cargo.toml changes.
- **FR-003** `obop-commands` SHALL have a Cargo feature `blob-gdrive` that controls whether `obop-blob-gdrive` is compiled. It SHALL be enabled by default.
- **FR-003a** `obop-commands` SHALL have a Cargo feature `media` that controls whether `obop-media` is compiled. It SHALL be enabled by default.
- **FR-004** The developer SHALL attempt `cargo build --target wasm32-unknown-unknown -p obop-commands --no-default-features` (or the equivalent feature combination that disables postgres and blob-gdrive).
- **FR-005** The spike SHALL produce a written list of every remaining build error, grouped by source crate, with a one-line fix estimate for each.
- **FR-006** If the build succeeds (zero errors), the spike SHALL record the `.wasm` file size.
- **FR-007** If the build fails, the spike SHALL still record partial size information if a `.wasm` file is produced, or note that none was produced.
- **FR-008** THE SYSTEM SHALL NOT modify crates outside `obop-storage` and `obop-commands` Cargo.toml and source files, except for workspace-level `[patch]` or target-specific dependency configuration if needed for `getrandom`.

## Edge cases

- **EC-001** A module in `obop-storage` that is currently unconditionally compiled uses both SQLite and PostgreSQL types (e.g. `spec.rs`, `testing.rs`). The feature gate must handle mixed modules without breaking the SQLite-only build.
- **EC-002** `obop-commands` code that calls blob-gdrive at the type level (trait bounds, function signatures) may fail to compile when the crate is absent. The gate must provide a stub or conditional compilation.

## Non-functional requirements

- **NFR-001** The server build (`cargo test --workspace` with default features) SHALL pass with no regressions after the feature gate is added.
- **NFR-002** The spike report SHALL be a Markdown file committed to the repository (location decided by the developer).

## Acceptance criteria (EARS)

- **AC-001** WHEN `cargo build -p obop-storage --no-default-features --target wasm32-unknown-unknown` is run, THE SYSTEM SHALL compile `obop-storage` without the PostgreSQL backend (or produce a catalogued list of remaining errors from non-postgres sources).
- **AC-002** WHEN `cargo build -p obop-storage` is run (default features), THE SYSTEM SHALL compile `obop-storage` with the PostgreSQL backend, identically to before the change.
- **AC-003** WHEN `cargo test --workspace` is run (default features), THE SYSTEM SHALL pass with no test regressions compared to the commit before the spike.
- **AC-004** WHEN the wasm32 build of `obop-commands` (with postgres and blob-gdrive off) succeeds, THE SYSTEM SHALL produce a `.wasm` file whose size is recorded in the spike report.
- **AC-005** IF the wasm32 build of `obop-commands` fails, THEN the spike report SHALL list every error with: source crate, error message summary, and a rough estimate (trivial / small / medium / large) of the fix.
- **AC-006** WHEN `cargo build -p obop-commands` is run (default features), THE SYSTEM SHALL compile with all dependencies, identically to before the change.

## Test outline

| AC | Setup | Action | Expected observable result |
|---|---|---|---|
| AC-001 | `wasm32-unknown-unknown` target installed | `cargo build -p obop-storage --no-default-features --target wasm32-unknown-unknown` | Compiles, or errors are only from non-postgres deps (rusqlite/wasm, getrandom, etc.) |
| AC-002 | None | `cargo build -p obop-storage` | Compiles with no warnings beyond current baseline |
| AC-003 | None | `cargo test --workspace` | Same pass/fail count as before the change |
| AC-004 | wasm32 target installed, postgres+blob off | `cargo build -p obop-commands --no-default-features --target wasm32-unknown-unknown` | `.wasm` file exists; size recorded |
| AC-005 | Same as AC-004 | Same as AC-004 | If errors, each one documented in spike report |
| AC-006 | None | `cargo build -p obop-commands` | Compiles identically to before |

## Open questions

- [x] Q-001: Feature name for `obop-blob-gdrive` gate on `obop-commands` → **`blob-gdrive`** (decided 2026-12-22)
- [x] Q-002: Feature-gate `obop-media` on `obop-commands` → **yes, include in spike scope** as feature `media` (decided 2026-12-22)
- [ ] Q-003: Does `getrandom` 0.4 need the `js` Cargo feature for `wasm32-unknown-unknown`, or should the spike target `wasm32-wasip1` instead? — owner: developer (to discover during spike)
- [ ] Q-004: Should `obop-registry` (which depends on `obop-storage`) also be feature-gated, or does it only use the storage trait and not the PG backend directly? — owner: developer (to discover during spike)
