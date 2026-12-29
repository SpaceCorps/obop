#!/usr/bin/env bash
# Run from the repository root. Exercise the real decision script with local
# responses only. Never invoke the hook or read a deployment credential.
set -euo pipefail
unset HEAD_SHA GITHUB_OUTPUT GITHUB_STEP_SUMMARY GITHUB_ACTIONS SLIPLANE_DEPLOY_HOOK_URL
export BY_HAND=false

git() {
  case "$1 $2" in
    "fetch -q") ;;
    "rev-parse HEAD") echo "${CHECKOUT:-new}" ;;
    "rev-parse FETCH_HEAD") echo new ;;
    "show new:daily/state.json") echo '{"used":[{"slug":"story","date":"2026-12-29"}]}' ;;
    "show new:src/deploy/control.Dockerfile") echo "FROM ghcr.io/spacecorps/obop:${TAG:-main}" ;;
    "ls-tree --name-only") echo story.md ;;
    "ls-remote origin") echo "newer refs/heads/main" ;;
    *) return 1 ;;
  esac
}

gh() {
  case "$*" in
    "api graphql "*) echo "2 SUCCESS ${LIVE:-old}" ;;
    *workflows/ci.yml*) echo "${CHECKS:-1 success}" ;;
    *workflows/image.yml*) echo "${IMAGE_RUN:-2 success}" ;;
    *runs/1/jobs*) echo "${ALL_JOB:-success}" ;;
    *contents/daily/state.json*) printf '{"used":[{"slug":"%s"}]}\n' "${PREVIOUS:-story}" ;;
    *steps?ref=old*) echo original ;;
    *steps?ref=new*) echo "${STEPS:-original}" ;;
    *) return 1 ;;
  esac
}

curl() {
  case "$*" in
    *sitemap-en.xml*) echo "<loc>https://example.test/blog/${POST:-story}/</loc>" ;;
    *) return 1 ;;
  esac
}

run_script() {
  source src/deploy/deploy-obop-dev.sh
}

check() {
  local result status=0
  result=$(run_script "${4:-decide}") || status=$?
  if [ "$status" != "$2" ] || [[ "$result" != *"$3"* ]]; then
    printf 'FAIL %s (exit %s)\n%s\n' "$1" "$status" "$result" >&2
    exit 1
  fi
  echo "ok $1"
}

check "a change without new posts deploys" 0 "go=true"
POST=other PREVIOUS=other check "a new post still deploys" 0 "go=true"
TAG=older check "pinned rollback stays in place" 1 "image is pinned"
LIVE=new check "the second completion does not deploy twice" 0 "go=false"
LIVE=new BY_HAND=true check "manual rehearsal remains available" 0 "go=true"
CHECKOUT=old check "main advanced during checkout" 0 "go=false"
CHECKS=running check "wait for CI" 0 "go=false"
IMAGE_RUN=running check "wait for image" 0 "go=false"
ALL_JOB=failure check "failed required checks" 1 "ended as failure"
IMAGE_RUN="2 failure" check "failed image" 1 "ended as failure"
STEPS=changed check "migration needs review" 1 "back up the database"
POST=other check "possible rollback" 1 "somebody may have put it back"
HEAD_SHA=new SLIPLANE_DEPLOY_HOOK_URL=https://example.invalid check "stale release skips hook" 0 "main has moved on" deploy
