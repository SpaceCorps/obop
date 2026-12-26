# Brownfield context: obop kernel crates for wasm32 build

Discovered: 2026-12-22 · Updated: 2026-12-26 (post-#317 kernel split, #319 move to src/crates/kernel/) · By: spec agent · Baseline: `cargo test --workspace` (not run; spike spec only)

Observed behavior is **evidence**, not necessarily the desired future contract.

## Repository structure

The kernel crates live in `src/crates/kernel/`. The spike targets `obop-commands` and its dependency tree. The build target is `wasm32-unknown-unknown`.

### Dependency tree (compile-time, from Cargo.toml)

```
obop-commands
├── obop-types (pure types)
├── obop-values (jiff, jiff-tzdb)
├── obop-masking (obop-types, serde_json)
├── obop-command-api (obop-masking, obop-registry, obop-storage, obop-types, obop-values, serde_json, uuid)
├── obop-command-brand (obop-brand, obop-command-api, obop-storage, serde_json)
├── obop-command-query (obop-command-api, obop-registry, obop-storage, obop-values, serde_json, icu_collator, icu_locale)
├── obop-command-sign (getrandom 0.4, lopdf, sha2)
├── obop-command-validation (obop-command-api, obop-registry, obop-storage, obop-values, serde_json)
├── obop-registry (obop-types, obop-values, obop-storage, serde, toml)
├── obop-storage (obop-storage-modules, obop-storage-pool, obop-storage-query, obop-storage-records, serde_json, sha2, rusqlite, postgres)
│   ├── obop-storage-pool (postgres, tokio-rustls, rustls, webpki-roots, tokio, serde_json)
│   ├── obop-storage-modules (obop-storage-pool, obop-storage-records, postgres, serde_json)
│   ├── obop-storage-query (...)
│   └── obop-storage-records (...)
├── obop-blob-select (obop-blob-gdrive, obop-blob-s3, obop-storage)
│   ├── obop-blob-gdrive (obop-storage, serde_json, ureq, base64, sha2, getrandom, url)
│   └── obop-blob-s3 (obop-keys, obop-storage, getrandom 0.4, hmac, roxmltree, serde_json, sha2, ureq, url)
├── obop-blob-route (obop-storage)
├── obop-keys (obop-storage, serde_json, sha2, getrandom 0.4, hkdf, hmac, chacha20poly1305)
├── obop-media (image)
├── serde_json, sha2, uuid, icu_locale
```

**Key structural notes (post-#317, #319):**
- `postgres`, `tokio`, `tokio-rustls`, `rustls`, `webpki-roots` live in **`obop-storage-pool`**, not `obop-storage` directly.
- `obop-storage-modules` also depends on `postgres` directly (in addition to `obop-storage-pool`).
- `obop-commands` depends on `obop-blob-select` (not `obop-blob-gdrive` directly). `obop-blob-select` brings both `obop-blob-gdrive` and `obop-blob-s3`.
- `obop-blob-s3` uses `ureq` (same HTTP client blocker as gdrive) plus `getrandom` 0.4.
- Sub-command crates (`obop-command-api`, `-brand`, `-query`, `-sign`, `-validation`) are new from #317. Several depend on `obop-storage` and `obop-registry`.
- `obop-command-sign` has `getrandom` 0.4 and `lopdf` — potential wasm concerns.

## Crate-by-crate wasm32 compatibility

### ✅ Likely compatible (no known wasm blockers)

| Crate | Deps | Notes |
|---|---|---|
| `obop-types` | none | Pure types, no I/O |
| `obop-masking` | obop-types, serde_json | Pure logic |
| `obop-brand` | icu_normalizer, icu_properties, sha2 | Pure computation; ICU4X 2.x supports wasm |
| `obop-values` | jiff, jiff-tzdb | jiff supports wasm32 (no-std friendly); bundled tz database is data-only |
| `serde_json` | — | wasm-compatible |
| `sha2` | — | Pure Rust, wasm-compatible |
| `uuid` (v7) | — | Needs `getrandom` for v7; see getrandom below |
| `icu_collator`, `icu_locale` | — | ICU4X 2.x targets wasm |
| `obop-media` | image (png, jpeg, gif, webp) | Pure Rust decoders, should build; may be large |
| `obop-storage-query` | — | Pure query building |
| `obop-storage-records` | — | Record types |

### ⚠️ Needs feature-gating or adaptation

| Crate | Blocker dep | Why it fails on wasm32 | Rough fix |
|---|---|---|---|
| **`obop-storage-pool`** | `postgres` 0.19 | Synchronous TCP sockets (`std::net::TcpStream`); cannot run in a browser | Feature-gate behind `postgres` cargo feature |
| **`obop-storage-pool`** | `tokio` 1 | Uses mio/epoll; no wasm32 support for the I/O reactor | Feature-gate with postgres (only used for TLS on PG connections) |
| **`obop-storage-pool`** | `tokio-rustls` 0.26 | Wraps tokio's `AsyncRead`/`AsyncWrite`; needs tokio | Feature-gate with postgres |
| **`obop-storage-pool`** | `rustls` 0.23 (with `ring` feature) | `ring` 0.17 uses assembly and C for crypto; partial wasm32 support exists but is fragile | Feature-gate with postgres |
| **`obop-storage-pool`** | `webpki-roots` 1 | Only useful with TLS; no wasm blocker itself but dead weight | Feature-gate with postgres |
| **`obop-storage-modules`** | `postgres` 0.19 | Same as above; also depends on `postgres` directly | Feature-gate behind `postgres` cargo feature |
| **`obop-storage`** | `postgres` 0.19 | Direct dep plus transitive through pool and modules | Feature-gate behind `postgres` cargo feature; forward to sub-crates |
| **`obop-storage`** | `rusqlite` 0.41 (`bundled`) | Bundles C SQLite compiled with `cc`; for wasm32 it switches to `sqlite-wasm-rs` automatically (default feature in rusqlite ≥0.41) | Should work — **to verify in spike** |
| **`obop-blob-gdrive`** | `ureq` 3 | Synchronous HTTP client; uses `std::net`/`rustls`; cannot run in a browser | Gate via `obop-blob-select` on `obop-commands` |
| **`obop-blob-s3`** | `ureq` 3 | Same as gdrive | Gate via `obop-blob-select` on `obop-commands` |
| **`obop-blob-s3`** | `getrandom` 0.4 | No default entropy on wasm32-unknown-unknown | Same as cross-cutting concern below |
| **`obop-keys`** | — | Pure Rust crypto (chacha20poly1305, hkdf, hmac, sha2). `getrandom` 0.4 is the only concern | Likely works if getrandom is configured (see below) |
| **`obop-command-sign`** | `getrandom` 0.4, `lopdf` | getrandom needs wasm config; lopdf wasm compat unknown | To discover during spike |
| **`obop-auth`** | `ring` 0.17 | Used for WebAuthn signature verification; ring uses native asm | **Not in obop-commands' deps** — only an issue if the spike scope grows |

### Crates needing `default-features = false` + forwarding feature

These crates depend (directly or transitively) on `obop-storage` and must propagate the `postgres` feature gate to prevent Cargo feature unification from re-enabling it:

| Crate | Depends on |
|---|---|
| `obop-storage-pool` | (leaf — owns postgres deps) |
| `obop-storage-modules` | obop-storage-pool |
| `obop-storage` | obop-storage-pool, obop-storage-modules |
| `obop-registry` | obop-storage |
| `obop-keys` | obop-storage |
| `obop-blob-route` | obop-storage |
| `obop-blob-gdrive` | obop-storage |
| `obop-blob-s3` | obop-keys, obop-storage |
| `obop-blob-select` | obop-blob-gdrive, obop-blob-s3, obop-storage |
| `obop-command-api` | obop-registry, obop-storage |
| `obop-command-brand` | obop-command-api, obop-storage |
| `obop-command-query` | obop-command-api, obop-registry, obop-storage |
| `obop-command-validation` | obop-command-api, obop-registry, obop-storage |
| `obop-commands` | (top — all of the above) |

### 🔍 Cross-cutting concerns

| Dep | Issue | Fix |
|---|---|---|
| `getrandom` 0.4 | On `wasm32-unknown-unknown`, getrandom has no default entropy source; needs `wasm_js` feature (renamed from `js` in getrandom 0.2) or a custom provider | Enable `getrandom/wasm_js` feature for the wasm build, or use `wasm32-wasip1` target instead |
| `image` (via obop-media) | Pure Rust but adds ~1–2 MB to wasm binary | Feature-gated behind `media` on obop-commands |

## obop-storage internal structure

The crate has three backends selected at runtime by connection string:
- `memory:` — in-memory (tests)
- `sqlite://` — rusqlite
- `postgres://` — synchronous postgres crate with TLS (tokio-rustls)

PostgreSQL code is split across three crates after #317:
- **`obop-storage-pool`** — connection pool, TLS negotiation (`tokio-rustls`, `rustls`, `webpki-roots`, `tokio`), the `postgres` crate itself.
- **`obop-storage-modules`** — module-level PG operations; depends on `postgres` directly.
- **`obop-storage`** — the `Backend` trait, `connect()` dispatch, PG backend modules (`pg*.rs`, `pgpool.rs`, `pool.rs`, `tls.rs`), plus its own `postgres` dep.

Feature-gating means wrapping all three crates' postgres code behind `#[cfg(feature = "postgres")]`, bottom-up from `obop-storage-pool`.

## obop-commands' use of wasm-hostile deps

`obop-commands` itself has no direct dependency on tokio, postgres, ring, or any network crate. Its wasm-hostile dependencies are **all transitive** through:
1. `obop-storage` (via sub-command crates and directly) → postgres, tokio, rustls, ring
2. `obop-blob-select` → `obop-blob-gdrive` + `obop-blob-s3` → ureq (HTTP client, uses std::net + rustls)
3. `obop-registry` → obop-storage (same as #1)
4. `obop-keys` → obop-storage (same as #1), getrandom
5. `obop-command-sign` → getrandom, lopdf

## Undocumented rules

- The `postgres` crate (not `tokio-postgres`) is synchronous; the TLS handshake uses a tokio oneshot runtime internally (`tls.rs` in `obop-storage-pool`). This is an unusual pattern — tokio is pulled in only for the TLS negotiation with postgres, not for general async I/O.
- `rusqlite` 0.41 with `bundled` feature should auto-select `sqlite-wasm-rs` on `wasm32-unknown-unknown`, but this has not been tested in this workspace.

## Unknowns → research tasks (for the spike itself)

- [ ] Does `rusqlite` 0.41 with `bundled` actually compile for `wasm32-unknown-unknown` in this workspace?
- [ ] What is the wasm binary size of `obop-commands` (with SQLite only)?
- [ ] Does `getrandom` 0.4 need the `wasm_js` feature, or does `wasm32-unknown-unknown` with `sqlite-wasm-rs` provide it?
- [ ] Does `jiff` 0.2 build cleanly for `wasm32-unknown-unknown`?
- [ ] Does `image` 0.25 build and how much binary size does it add?
- [ ] Does `lopdf` (in `obop-command-sign`) build for wasm32?
