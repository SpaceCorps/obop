# Decisions: wasm-spike

## D-001 – Spike approved as first step of the browser-demo capability
- **Date:** 2026-12-21
- **Decided by:** Mikael (product owner)
- **Context:** The distribution-and-business-model proposal (venuedesk PR #31) describes running obop's command layer in the browser via WebAssembly to provide a zero-cost demo for visitors. Section 5.1 proposes a one-to-two-day spike as the first step: feature-gate PostgreSQL in `obop-storage` and attempt a `wasm32-unknown-unknown` build of `obop-commands` to list the real work.
- **Options considered:** (A) spike first, then build; (B) build directly without spiking; (C) fake the backend in the browser instead of compiling obop.
- **Decision:** Option A — spike first. The proposal was approved in the weekly meeting on 21 December 2026 and merged as venuedesk PR #31.
- **Rejected alternatives:** (B) too risky without knowing the build errors; (C) would have to be rebuilt later and wouldn't prove obop's real code works in the browser.
- **Affects:** `obop-storage` (feature gate), `obop-commands` (wasm build attempt), this spec.
- **Follow-up:** Full browser build, SQLite persistence, and the wasm package crate — scoped after the spike reports its findings.

## D-002 – Feature names and obop-media gate
- **Date:** 2026-12-22
- **Decided by:** Javier (developer)
- **Context:** The spec needed names for the feature flags on `obop-commands`, and whether `obop-media` (the `image` crate, ~1–2 MB in wasm) should also be gated.
- **Decision:** (1) The feature gating `obop-blob-gdrive` is named `blob-gdrive`. (2) `obop-media` is included in the spike scope, gated behind a `media` feature on `obop-commands`.
- **Rationale:** `blob-gdrive` matches the crate name. Gating `obop-media` now avoids carrying ~1–2 MB of image codecs in the wasm binary when the browser demo won't use server-side image processing.
- **Affects:** `obop-commands` Cargo.toml (two new default features: `blob-gdrive`, `media`), spec FR-003 and FR-003a.
