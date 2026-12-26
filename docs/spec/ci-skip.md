# CI: skip the Rust job on web-only pull requests (PROPOSED)

> Status: PROPOSED. Date: 2026-12-26. Scope: `.github/workflows/ci.yml` only.
> Nothing here is ruled; only `docs/DECISIONS.md` is binding.

## Why

CI runs every job on every pull request, even when the diff cannot affect the
job's output. PR #277, for example, changes four files under `src/web/` and
nothing else, yet the full Rust job (compile, clippy, test, restore drill) runs
too. Skipping it when no Rust-relevant file changed saves runner time and frees
capacity.

## Goals

1. A pull request that touches only web files skips the Rust job.
2. Pushes to `main` and `deploy` still run everything.
3. The merge gate (`all`) stays safe: a skipped Rust job is accepted only when
   the filter decided it, never on a failure.

## What changes

Three edits to `.github/workflows/ci.yml`. Nothing else changes.

### 1. New `changes` job

Runs before `rust`. On a push it outputs `rust=true` (run everything). On a
pull request it lists the changed files:

- Any file outside `src/web/` → `rust=true`.
- A file inside `src/web/` that Rust compiles in or reads at test time →
  `rust=true` (see [Shared files](#shared-files) below).
- Every file inside `src/web/` and none are shared → `rust=false`.

```yaml
  # Which jobs have work to do. Pushes to main and deploy run everything;
  # pull requests skip a job when no file in the diff can affect it.
  changes:
    runs-on: ubuntu-latest
    outputs:
      rust: ${{ steps.check.outputs.rust }}
    steps:
      - uses: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09 # v5
        with:
          fetch-depth: 0
      - id: check
        run: |
          if [ "${{ github.event_name }}" != "pull_request" ]; then
            echo "rust=true" >> "$GITHUB_OUTPUT"
            exit 0
          fi

          # Web files that Rust compiles in (include_str!) or reads at test
          # time. When a new include_str!("...web/...") is added to a Rust
          # file, its path must be added here too.
          read -r -d '' shared <<'LIST' || true
          src/web/packages/client/openapi.json
          src/web/apps/backoffice/src/csvRead.fixtures.json
          src/web/packages/ui/src/brand.fixtures.json
          src/web/apps/backoffice/src/displayCondition.fixtures.json
          src/web/apps/backoffice/src/collation.fixtures.json
          src/web/apps/backoffice/src/patterns.fixtures.json
          src/web/packages/trip-core/src/track.fixtures.json
          src/web/apps/backoffice/src/apps/accounting/BookingSettings.tsx
          src/web/apps/platform/src/names.fixtures.json
          src/web/apps/site/data/builtin/connectors.toml
          LIST

          base="${{ github.event.pull_request.base.sha }}"
          if ! files=$(git diff --no-renames --name-only "$base"..."${{ github.sha }}"); then
            echo "git diff failed; assuming Rust is needed"
            echo "rust=true" >> "$GITHUB_OUTPUT"
            exit 0
          fi
          if [ -z "$files" ]; then
            echo "No changed files; assuming Rust is needed"
            echo "rust=true" >> "$GITHUB_OUTPUT"
            exit 0
          fi

          rust=false
          while IFS= read -r f; do
            case "$f" in
              src/web/*)
                if printf '%s\n' $shared | grep -qxF "$f"; then
                  rust=true; break
                fi ;;
              *) rust=true; break ;;
            esac
          done <<< "$files"

          echo "rust=$rust" >> "$GITHUB_OUTPUT"
          echo "Rust needed: $rust"
```

### 2. `rust` job: add `needs` and `if`

```yaml
  rust:
    needs: [changes]
    if: needs.changes.outputs.rust == 'true'
    runs-on: ubuntu-latest
    # ... rest unchanged
```

### 3. `all` job: accept a justified skip

```yaml
  all:
    if: always()
    needs: [changes, rust, web, e2e, lockfiles, licences]
    runs-on: ubuntu-latest
    steps:
      - run: |
          # Rust: success, or skipped only when changes decided it was not needed.
          case "${{ needs.rust.result }}" in
            success) ;;
            skipped) test "${{ needs.changes.outputs.rust }}" = false ;;
            *) exit 1 ;;
          esac
          test "${{ needs.changes.result }}" = success
          test "${{ needs.web.result }}" = success
          test "${{ needs.e2e.result }}" = success
          test "${{ needs.lockfiles.result }}" = success
          test "${{ needs.licences.result }}" = success
```

## Shared files

Ten files under `src/web/` are compiled into Rust binaries (`include_str!`) or
read from disk by Rust tests. A change to any of them must trigger the Rust
job.

| File | Mechanism |
|---|---|
| `web/packages/client/openapi.json` | read at test time (drift gate) |
| `web/apps/backoffice/src/csvRead.fixtures.json` | `include_str!` |
| `web/packages/ui/src/brand.fixtures.json` | `include_str!` |
| `web/apps/backoffice/src/displayCondition.fixtures.json` | `include_str!` |
| `web/apps/backoffice/src/collation.fixtures.json` | `include_str!` |
| `web/apps/backoffice/src/patterns.fixtures.json` | `include_str!` |
| `web/packages/trip-core/src/track.fixtures.json` | `include_str!` |
| `web/apps/backoffice/src/apps/accounting/BookingSettings.tsx` | `include_str!` |
| `web/apps/platform/src/names.fixtures.json` | read at test time |
| `web/apps/site/data/builtin/connectors.toml` | read at test time |

When someone adds a new `include_str!("...web/...")` to a Rust file, the path
must be added to the `shared` list in the `changes` job.

## What stays the same

- `web`, `e2e`, `lockfiles` and `licences` jobs: unchanged.
- Pushes to `main` and `deploy`: always run everything.
- The `advisories` job: already not part of the required check.

## Expected gain

4 of the last 43 commits on `main` would have skipped Rust (all web-only text
and site fixes). Small today; a next step could add similar rules for
docs-only or Rust-only PRs.

## Risks

1. A new `include_str!` referencing a web file without updating the shared list
   could hide a Rust failure on a web-only PR. To catch this, a lint step in
   a job that always runs (for example `web` or `lockfiles`) greps Rust files
   for `include_str!("...web/...")` paths and fails when one is missing from
   the shared list in the `changes` job. This makes a forgotten entry a CI
   failure instead of a silent skip.

## Open questions

1. Should docs-only PRs (only `docs/`, `daily/`, `README.md`, `LICENSE`,
   `NOTICE`) also skip Rust? That would cover more commits but is a separate
   change.
