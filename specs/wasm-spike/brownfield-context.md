# Brownfield context: obop kernel crates for wasm32 build

Discovered: 2026-12-22 · By: spec agent · Baseline: `cargo test --workspace` (not run; spike spec only)

Observed behavior is **evidence**, not necessarily the desired future contract.

## Repository structure

The kernel crates live in `crates/kernel/`. The spike targets `obop-commands` and its dependency tree. The build target is `wasm32-unknown-unknown`.

### Dependency tree (compile-time, from Cargo.toml)

```
obop-commands
├── obop-types          (no deps — pure types)
├── obop-values         (jiff, jiff-tzdb)
├── obop-brand          (icu_normalizer, icu_properties, sha2)
├── obop-registry       (obop-types, obop-values, obop-storage, serde, toml)
├── obop-masking        (obop-types, serde_json)
├── obop-storage        (serde_json, obop-values, sha2, rusqlite, postgres, tokio-rustls, rustls, webpki-roots, tokio)
├── obop-blob-gdrive    (obop-storage, serde_json, ureq, base64, sha2, getrandom, url)
├── obop-keys           (obop-storage, serde_json, sha2, getrandom, hkdf, hmac, chacha20poly1305)
├── obop-media          (image)
├── getrandom
├── serde_json, sha2, uuid, icu_collator, icu_locale
```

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

### ⚠️ Needs feature-gating or adaptation

| Crate | Blocker dep | Why it fails on wasm32 | Rough fix |
|---|---|---|---|
| **`obop-storage`** | `postgres` 0.19 | Synchronous TCP sockets (`std::net::TcpStream`); cannot run in a browser | Feature-gate behind `postgres` cargo feature |
| **`obop-storage`** | `tokio` 1 | Uses mio/epoll; no wasm32 support for the I/O reactor | Feature-gate with postgres (only used for TLS on PG connections) |
| **`obop-storage`** | `tokio-rustls` 0.26 | Wraps tokio's `AsyncRead`/`AsyncWrite`; needs tokio | Feature-gate with postgres |
| **`obop-storage`** | `rustls` 0.23 (with `ring` feature) | `ring` 0.17 uses assembly and C for crypto; partial wasm32 support exists but is fragile | Feature-gate with postgres |
| **`obop-storage`** | `webpki-roots` 1 | Only useful with TLS; no wasm blocker itself but dead weight | Feature-gate with postgres |
| **`obop-storage`** | `rusqlite` 0.41 (`bundled`) | Bundles C SQLite compiled with `cc`; for wasm32 it switches to `sqlite-wasm-rs` automatically (default feature in rusqlite ≥0.41) | Should work — **to verify in spike** |
| **`obop-blob-gdrive`** | `ureq` 3 | Synchronous HTTP client; uses `std::net`/`rustls`; cannot run in a browser | Feature-gate the whole crate behind a cargo feature on `obop-commands` |
| **`obop-keys`** | — | Pure Rust crypto (chacha20poly1305, hkdf, hmac, sha2). `getrandom` 0.4 is the only concern | Likely works if getrandom is configured (see below) |
| **`obop-auth`** | `ring` 0.17 | Used for WebAuthn signature verification (ES256, EdDSA, RS256); ring uses native asm | **Not in obop-commands' deps** — only an issue if the spike scope grows |

### 🔍 Cross-cutting concerns

| Dep | Issue | Fix |
|---|---|---|
| `getrandom` 0.4 | On `wasm32-unknown-unknown`, getrandom has no default entropy source; needs `js` feature or a custom provider | Enable `getrandom/js` feature for the wasm build, or use `wasm32-wasip1` target instead |
| `image` (via obop-media) | Pure Rust but adds ~1–2 MB to wasm binary | May want to feature-gate obop-media on obop-commands for wasm builds |

## obop-storage internal structure

The crate has three backends selected at runtime by connection string:
- `memory:` — in-memory (tests)
- `sqlite://` — rusqlite
- `postgres://` — synchronous postgres crate with TLS (tokio-rustls)

All PostgreSQL code lives in clearly separated modules: `pg.rs`, `pg_hist.rs`, `pg_import.rs`, `pg_index.rs`, `pg_query.rs`, `pg_sql.rs`, `pg_swap.rs`, `pg_typed.rs`, `pgpool.rs`, `pool.rs`, `tls.rs` and their test files. The `mod` declarations are unconditional in `lib.rs` today.

The `Backend` trait and `connect()` function dispatch to the right backend. Feature-gating means:
1. Wrap the `mod pg*`, `mod pool*`, `mod tls*` declarations in `#[cfg(feature = "postgres")]`.
2. Guard the `postgres`, `tokio`, `tokio-rustls`, `rustls`, `webpki-roots` deps with the same feature.
3. Guard the `Pg` variant in the backend enum and the `connect()` match arm.
4. Keep `rusqlite` and `memory` unconditional.

## obop-commands' use of wasm-hostile deps

`obop-commands` itself has no direct dependency on tokio, postgres, ring, or any network crate. Its wasm-hostile dependencies are **all transitive** through:
1. `obop-storage` → postgres, tokio, rustls, ring
2. `obop-blob-gdrive` → ureq (HTTP client, uses std::net + rustls)
3. `obop-registry` → obop-storage (same as #1)
4. `obop-keys` → obop-storage (same as #1), getrandom
5. `obop-migrate` (via obop-pkg, not a direct dep of obop-commands)

## Undocumented rules

- The `postgres` crate (not `tokio-postgres`) is synchronous; the TLS handshake uses a tokio oneshot runtime internally (`tls.rs`). This is an unusual pattern — tokio is pulled in only for the TLS negotiation with postgres, not for general async I/O.
- `rusqlite` 0.41 with `bundled` feature should auto-select `sqlite-wasm-rs` on `wasm32-unknown-unknown`, but this has not been tested in this workspace.

## Unknowns → research tasks (for the spike itself)

- [ ] Does `rusqlite` 0.41 with `bundled` actually compile for `wasm32-unknown-unknown` in this workspace?
- [ ] What is the wasm binary size of `obop-commands` (with SQLite only)?
- [ ] Does `getrandom` 0.4 need the `js` feature, or does `wasm32-unknown-unknown` with `sqlite-wasm-rs` provide it?
- [ ] Does `jiff` 0.2 build cleanly for `wasm32-unknown-unknown`?
- [ ] Does `image` 0.25 build and how much binary size does it add?
