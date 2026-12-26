# Decisions: wasm-spike

## WS-1 – Spike approved as first step of the browser-demo capability
- **Date:** 2026-12-21
- **Decided by:** Mikael (product owner)
- **Context:** The distribution-and-business-model proposal (venuedesk PR #31) describes running obop's command layer in the browser via WebAssembly to provide a zero-cost demo for visitors. Section 5.1 proposes a one-to-two-day spike as the first step: feature-gate PostgreSQL in `obop-storage` and attempt a `wasm32-unknown-unknown` build of `obop-commands` to list the real work.
- **Options considered:** (A) spike first, then build; (B) build directly without spiking; (C) fake the backend in the browser instead of compiling obop.
- **Decision:** Option A — spike first. The proposal was approved in the weekly meeting on 21 December 2026 and merged as venuedesk PR #31.
- **Rejected alternatives:** (B) too risky without knowing the build errors; (C) would have to be rebuilt later and wouldn't prove obop's real code works in the browser.
- **Affects:** kernel crates (feature gates), `obop-commands` (wasm build attempt), this spec.
- **Follow-up:** Full browser build, SQLite persistence, and the wasm package crate — scoped after the spike reports its findings.

## WS-2 – Feature names and obop-media gate
- **Date:** 2026-12-22
- **Decided by:** Javier (developer)
- **Context:** The spec needed names for the feature flags on `obop-commands`, and whether `obop-media` (the `image` crate, ~1–2 MB in wasm) should also be gated.
- **Decision:** (1) `obop-media` is included in the spike scope, gated behind a `media` feature on `obop-commands`. (2) The blob feature is named `blob` (updated from `blob-gdrive` in WS-3).
- **Rationale:** Gating `obop-media` now avoids carrying ~1–2 MB of image codecs in the wasm binary when the browser demo won't use server-side image processing.
- **Affects:** `obop-commands` Cargo.toml (two new default features: `blob`, `media`), spec FR-003 and FR-003a.

## WS-3 – Widened scope: all kernel crates, bottom-up approach, blob gate covers select
- **Date:** 2026-12-26
- **Decided by:** Reviewer feedback (PR #333, @rorychatt), adopted
- **Context:** FR-008 originally restricted changes to only `obop-storage` and `obop-commands`. This made the spike impossible because Cargo unifies features: every crate that depends on `obop-storage` with default features re-enables `postgres`. After #317 (kernel split), postgres code is spread across `obop-storage-pool`, `obop-storage-modules`, and `obop-storage`. Additionally, `obop-commands` depends on `obop-blob-select` (not `obop-blob-gdrive` directly), and `obop-blob-select` also brings `obop-blob-s3` (which uses `ureq`).
- **Decision:** (1) FR-008 widened to allow changes in any kernel crate. (2) The spike follows a bottom-up strategy (storage sub-crates first, then one crate at a time upward). (3) The blob feature on `obop-commands` is renamed from `blob-gdrive` to `blob` and gates `obop-blob-select` (covering both gdrive and s3). (4) FR-009 added requiring `default-features = false` and forwarding features throughout the dependency path.
- **Rationale:** Reviewer correctly identified that the narrow scope was unworkable with Cargo's feature model. Bottom-up approach catches breakage at each level instead of debugging a wall of errors at the top.
- **Affects:** FR-003, FR-008, FR-009 (new), approach section, brownfield dependency tree.

## WS-4 – obop-registry needs feature-gating
- **Date:** 2026-12-26
- **Decided by:** Reviewer feedback (PR #333, Q-004 answer)
- **Context:** Q-004 asked whether `obop-registry` needs its own feature gate. It depends on `obop-storage`, so Cargo feature unification means it must use `default-features = false` and forward a `postgres` feature — same as every other crate on the path.
- **Decision:** Yes, `obop-registry` needs `default-features = false` on its `obop-storage` dependency and a forwarding `postgres` feature.
- **Affects:** FR-009, brownfield forwarding-feature table.
