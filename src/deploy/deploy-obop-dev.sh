#!/usr/bin/env bash
# Deploy the newest tested main to obop.dev (.github/workflows/deploy.yml).
#
#   src/deploy/deploy-obop-dev.sh decide     is main ready and different from production?
#   src/deploy/deploy-obop-dev.sh rehearse   start that image here as the control plane, look at it
#   src/deploy/deploy-obop-dev.sh deploy     let Sliplane deploy, wait for it, look at obop.dev
#
# Only `deploy` changes anything. It needs SLIPLANE_DEPLOY_HOOK_URL, the address that makes
# Sliplane deploy this one service: a secret, never printed. HEAD_SHA is the commit of main all
# three speak about (`decide` finds it when it is not set). BY_HAND=true allows an intentional
# redeploy and reports conditions that would stop an automatic deploy.
# Needs git, gh (signed in), curl, jq and docker.
set -euo pipefail
export LC_ALL=C # sort and comm have to agree on the order

repo=${GITHUB_REPOSITORY:-SpaceCorps/obop}
image=ghcr.io/spacecorps/obop
# The name under which Sliplane reports the deploys of the service `obop-platform` to GitHub.
environment="obop-platform - obop"
# These three are set to something else only to try this script out.
site=${OBOP_DEV_SITE:-https://obop.dev}
reported_within=${REPORTED_WITHIN:-600}
right_within=${RIGHT_WITHIN:-300}

say() {
  echo "$*"
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then echo "$*" >> "$GITHUB_STEP_SUMMARY"; fi
}
die() {
  say "Stopped: $*"
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$*"; fi
  exit 1
}
output() { if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "$1" >> "$GITHUB_OUTPUT"; else echo "-> $1"; fi; }
by_hand() { [ "${BY_HAND:-}" = true ]; }
listed() { echo "${1//$'\n'/, }"; }

# The status of an address, 000 when nothing answers. The random query goes past every cache.
code() { curl -s -o /dev/null -m 10 -w '%{http_code}' "$1?v=$RANDOM$RANDOM" || true; }

# The posts named in a state file of the daily task, which is the input.
named() { jq -r '.used[].slug' | tr -d '\r' | sort -u; }

# The daily posts of main that the site at $1 does not have. Fails when its sitemap lists no post.
missing() {
  local there
  there=$(curl -fsS -m 20 --retry 3 --retry-all-errors "$1/sitemap-en.xml?v=$RANDOM$RANDOM" |
    grep -oE '/blog/[^/<]+/</loc>' | cut -d/ -f3 | sort -u) || return 1
  comm -23 <(echo "$posts") <(echo "$there")
}

# Looks at the site at $1 as a visitor would and stops at the first thing that is not right, which
# is then in $wrong.
look() {
  local path answer gone
  for path in /readyz /healthz / /app/ /docs/ /pricing/ /blog/ /blog/feed.xml /sitemap.xml $newest; do
    answer=$(code "$1$path")
    if [ "$answer" != 200 ]; then
      wrong="$path answers $answer"
      return 1
    fi
  done
  gone=$(missing "$1") || gone="all of them, there is no list"
  if [ -n "$gone" ]; then
    wrong="posts are missing ($(listed "$gone"))"
    return 1
  fi
  # Without its trial the control plane would hand out instances with no end (docs/ISSUES.md AA14).
  if ! curl -fsS -m 20 "$1/api/platform/plans" | jq -e '.trial.days > 0' > /dev/null; then
    wrong="the free trial is not on offer"
    return 1
  fi
}

# The deploys Sliplane has reported to GitHub, the newest first: number, state, commit. One that
# fails may never get an end: its state then stays IN_PROGRESS.
deploys() {
  # shellcheck disable=SC2016 # the variables are the ones of the query, not of the shell
  gh api graphql -F owner="${repo%/*}" -F name="${repo#*/}" -F environment="$environment" -f query='
    query($owner: String!, $name: String!, $environment: String!) {
      repository(owner: $owner, name: $name) {
        deployments(environments: [$environment], first: 30, orderBy: {field: CREATED_AT, direction: DESC}) {
          nodes { databaseId commitOid latestStatus { state } }
        }
      }
    }' --jq '.data.repository.deployments.nodes[] | "\(.databaseId) \(.latestStatus.state // "NONE") \(.commitOid)"'
}

# How the workflow $1 ended for this commit: success, running, none (GitHub never started it) or
# what went wrong.
ended() {
  local run
  run=$(gh api "repos/$repo/actions/workflows/$1.yml/runs?head_sha=$head&branch=main&event=push&per_page=1" \
    --jq '.workflow_runs[0] | if . == null then "none" elif .status != "completed" then "running" else "\(.id) \(.conclusion)" end') || return 1
  case $run in
    none | running) echo "$run" ;;
    *)
      # `ci` has an answer of its own, the job `all`: a security advisory that is published today
      # makes the run red and main no worse than it was (ci.yml, `advisories`).
      if [ "$1" = ci ]; then
        gh api "repos/$repo/actions/runs/${run% *}/jobs?per_page=100" --jq '.jobs[] | select(.name == "all") | .conclusion'
      else
        echo "${run#* }"
      fi
      ;;
  esac
}

# Why this deploy is a person's to decide. Prints nothing when it may go by itself. $1: the posts
# that wait. $2: the commit of the most recent successful deployment.
objection() {
  local live=$2 back steps before after
  if [ -z "$live" ]; then
    echo "Sliplane has reported no finished deploy, so nobody knows what obop.dev runs"
    return
  fi
  back=$(gh api -H "Accept: application/vnd.github.raw+json" "repos/$repo/contents/daily/state.json?ref=$live" | named) || return 1
  back=$(comm -12 <(echo "$back") <(echo "$1"))
  if [ -n "$back" ]; then
    echo "obop.dev was last deployed from $live and lacks posts of that commit ($(listed "$back")): an older version runs there, and somebody may have put it back"
    return
  fi
  # An older version refuses a database that a newer one has changed, so there is no way back.
  steps="repos/$repo/contents/src/crates/kernel/obop-migrate/src/steps"
  before=$(gh api "$steps?ref=$live" --jq '.[] | .name + " " + .sha') || return 1
  after=$(gh api "$steps?ref=$head" --jq '.[] | .name + " " + .sha') || return 1
  if [ "$before" != "$after" ]; then
    echo "this version changes the form of the database (the migration steps differ from those of $live), and no older version opens it after that: back up the database first"
  fi
}

decide() {
  local waiting='' workflow answer why all live
  if ! waiting=$(missing "$site"); then
    by_hand || die "obop.dev has no list of its posts, so it is not well: a person has to look first"
    say "obop.dev is not well: it has no list of its posts."
  elif [ -n "$waiting" ]; then
    say "Not live yet: $(listed "$waiting")."
  fi
  # The image and CI can finish close together. The second serialized run must
  # not restart the same release. A missing post still needs a rollback check.
  all=$(deploys) || die "GitHub did not say what obop.dev runs now"
  live=$(awk '$2 == "SUCCESS" {print $3; exit}' <<< "$all")
  if ! by_hand && [ "$live" = "$head" ] && [ -z "$waiting" ]; then
    say "obop.dev already runs $head."
    output go=false
    return
  fi
  if ! by_hand && ! git show "$head:src/deploy/control.Dockerfile" | grep -Fx "FROM $image:main" > /dev/null; then
    die "the control plane image is pinned. Check the rollback before resuming automatic deployment"
  fi
  for workflow in ci image; do
    answer=$(ended "$workflow") || die "GitHub did not say how \`$workflow\` ended for $head"
    if [ "$answer" = none ]; then
      # Right after a push it is only late.
      sleep 30
      answer=$(ended "$workflow") || die "GitHub did not say how \`$workflow\` ended for $head"
    fi
    case $answer in
      success) ;;
      running)
        by_hand && die "\`$workflow\` has not finished for $head: run this again when it has"
        say "\`$workflow\` has not finished for $head. This job runs again when it has."
        output go=false
        return
        ;;
      none) die "GitHub has not started \`$workflow\` for $head, so nobody knows whether main is fit to deploy" ;;
      *) die "\`$workflow\` ended as ${answer:-nothing} for $head, so main is not fit to deploy" ;;
    esac
  done
  why=$(objection "$waiting" "$live") || die "GitHub did not say what obop.dev runs now"
  if [ -n "$why" ]; then
    by_hand || die "a person has to decide this deploy: $why"
    say "Mind this: $why."
  fi
  say "main is tested and built at $head."
  output go=true
}

rehearse() {
  local built base='' why left=30 name=obop-dev-rehearsal-$$
  docker pull -q "$image:main" > /dev/null || die "$image:main cannot be fetched"
  built=$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image:main")
  [ "$built" = "$head" ] || die "$image:main is built from ${built:-an unknown commit}, not from $head"
  # shellcheck disable=SC2064 # the name is wanted as it is now
  trap "docker rm -f $name > /dev/null 2>&1; docker rmi $name > /dev/null 2>&1" EXIT
  # What Sliplane builds, with the settings of the service. The values lead nowhere, and an empty
  # database gives the control plane nothing to set up. A setting that a version needs has to be on
  # the service first, and then here. Two things are not tried: the sign-in of the entry point with
  # SLIPLANE_API_KEY, and the command that is set on the service (the same as in the file).
  docker build -q -t "$name" -f src/deploy/control.Dockerfile src/deploy > /dev/null || die "src/deploy/control.Dockerfile does not build"
  docker run -d --name "$name" -p 127.0.0.1::8080 --tmpfs /data \
    -e OBOP_PUBLIC_URL=https://obop.dev -e OBOP_COMMUNITY=0 -e OBOP_TRIAL_DAYS=14 -e OBOP_TRIAL_MAX_INSTANCES=5 \
    -e OBOP_SECRET_KEY="$(openssl rand -hex 32)" -e OBOP_IMAGE="$image:$head" \
    -e SLIPLANE_ACCOUNT=rehearsal -e OBOP_SLIPLANE_PROJECT=rehearsal -e OBOP_SLIPLANE_SERVER=rehearsal \
    -e OBOP_CELL_ADMIN_URL=postgres://rehearsal@127.0.0.1:9/rehearsal -e OBOP_CELL_INSTANCE_HOST=127.0.0.1 \
    "$name" > /dev/null || die "the image of $head does not start"
  until base=$(docker port "$name" 8080/tcp 2> /dev/null) && [ "$(code "http://$base/readyz")" = 200 ]; do
    left=$((left - 1))
    if [ "$left" = 0 ] || [ "$(docker inspect --format '{{.State.Running}}' "$name")" != true ]; then
      docker logs "$name" 2>&1 | tail -20
      why=$(docker logs "$name" 2>&1 | tail -1)
      die "the image of $head does not start as the control plane: ${why:-no answer, and nothing in its log}"
    fi
    sleep 1
  done
  look "http://$base" || die "the image of $head starts, but $wrong"
  say "The image of $head starts as the control plane and has every daily post."
}

deploy() {
  local newer before now until
  [ -n "${SLIPLANE_DEPLOY_HOOK_URL:-}" ] ||
    die "the repository has no secret SLIPLANE_DEPLOY_HOOK_URL yet, so nothing was deployed (docs/DEPLOY.md)"
  if by_hand && [ "$(gh api "repos/$repo/collaborators/${GITHUB_TRIGGERING_ACTOR:-}/permission" --jq .permission)" != admin ]; then
    die "only an administrator of the repository deploys by hand"
  fi
  # Sliplane takes main and its image as they are at that moment. The image of a newer commit takes
  # minutes to build, so a look right before the deploy is enough to know that it gets this one.
  newer=$(git ls-remote origin refs/heads/main | cut -f1) && [ -n "$newer" ] || die "GitHub did not say where main is"
  if [ "$newer" != "$head" ]; then
    by_hand && die "main has moved on from $head: run this again when the newer commit is tested"
    say "main has moved on from $head. This job runs again when the newer commit is tested."
    return
  fi
  before=$(deploys) || die "GitHub did not say which deploy was the last one"
  curl -fsS -m 60 -o /dev/null "$SLIPLANE_DEPLOY_HOOK_URL" || die "Sliplane did not take the deploy"
  echo "Sliplane took the deploy."
  until=$((SECONDS + reported_within))
  while :; do
    if [ "$SECONDS" -ge "$until" ]; then
      if look "$site"; then wrong="obop.dev looks right"; else wrong="on obop.dev, $wrong"; fi
      die "Sliplane has not reported the end of the deploy in time, so look at the log of the service ($wrong)"
    fi
    sleep 10
    now=$(deploys) || continue
    case ${now%%$'\n'*} in
      "${before%% *} "*) ;; # still the one before
      *" SUCCESS $head") break ;;
      *" SUCCESS "*) die "Sliplane has deployed another commit than $head: look at what obop.dev runs now (${now%%$'\n'*})" ;;
      *" FAILURE "* | *" ERROR "*) die "Sliplane says that the deploy of $head failed: look at obop.dev and at the log of the service" ;;
    esac
  done
  until=$((SECONDS + right_within))
  until look "$site"; do
    [ "$SECONDS" -lt "$until" ] || die "obop.dev is not right after the deploy of $head: $wrong"
    sleep 10
  done
  say "obop.dev is deployed from $head, and every daily post is live."
}

git fetch -q origin main
head=${HEAD_SHA:-$(git rev-parse FETCH_HEAD)}
state=$(git show "$head:daily/state.json") || die "there is no daily/state.json at $head"
# The posts the daily task has noted, as far as main still has them, and the pages of its last day.
posts=$(git ls-tree --name-only "$head:src/web/apps/site/content/en/blog" | sed -n 's/\.md$//p' | sort | comm -12 - <(named <<< "$state"))
[ -n "$posts" ] || die "main has none of the posts that daily/state.json names: has the blog moved?"
newest=$(jq -r '(.used | map(.date) | max) as $day | .used[] | select(.date == $day) | .slug' <<< "$state" | tr -d '\r' | sort -u | comm -12 - <(echo "$posts") | sed 's#.*#/blog/&/#')
wrong=
case ${1:-} in
  decide)
    if [ "$(git rev-parse HEAD)" != "$head" ]; then
      by_hand && die "main moved during checkout. Run this again for the latest commit"
      say "main moved during checkout. Its own checks will trigger a new run."
      output go=false
      exit 0
    fi
    output "head=$head"
    decide
    ;;
  rehearse) rehearse ;;
  deploy) deploy ;;
  *)
    echo "usage: $0 decide|rehearse|deploy" >&2
    exit 2
    ;;
esac
