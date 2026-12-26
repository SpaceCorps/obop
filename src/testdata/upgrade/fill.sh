#!/usr/bin/env bash
# Fill an instance of an older obop with real use, through its own command line and HTTP API, and
# write what was put in to facts.json. The stored databases beside this file were made with it
# (README.md). Needs curl, jq and openssl.
#
#   fill.sh OBOP DATABASE_URL FACTS.json [PORT]
#
# OBOP is the program of the old release, DATABASE_URL an empty database (sqlite:// or postgres://).
# Everything in here is invented, the passwords and keys included: they protect nothing.
set -euo pipefail

obop=$1 db=$2 facts=$3 port=${4:-18499}
here=$(cd "$(dirname "$0")" && pwd)
url=http://127.0.0.1:$port
pw="fixture password 01"
export OBOP_SECRET_KEY=0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b
export OBOP_DATABASE_URL=$db OBOP_AUTO_MIGRATE=1 OBOP_REQUIRE_MFA_FOR_ADMINS=0
unset OBOP_BACKUP_DIR OBOP_BACKUP_KEY OBOP_BLOB_DIR OBOP_BLOB_STORE OBOP_TOKEN

log() { echo "fill: $*" >&2; }
# The command line of the old program; what it prints is shown only when it fails.
cli() {
  local out
  out=$("$obop" "$@" 2>&1) || { log "obop $* failed: $out"; exit 1; }
}

# api TOKEN MODEL.COMMAND JSON: the answer, or the end of the script with the refusal. A server that
# says it is busy changed nothing and is asked again.
api() {
  local out code _
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    out=$(curl -sS -X POST -w '\n%{http_code}' -H "authorization: Bearer $1" \
      -H 'content-type: application/json' -d "$3" "$url/api/${2/.//}")
    code=${out##*$'\n'} out=${out%$'\n'*}
    [ "$code" = 503 ] || break
    sleep 1
  done
  if [ "$code" -ge 400 ]; then
    log "$2 answered $code: $out"
    exit 1
  fi
  echo "$out"
}
# make TOKEN MODEL JSON: create a record, print its id.
make() { api "$1" "$2.create" "$3" | jq -er '.value.id'; }
sign_in() {
  curl -sS -X POST -H 'content-type: application/json' \
    -d "$(jq -nc --arg u "$1" --arg p "$pw" '{username:$u,password:$p}')" "$url/api/auth/login"
}
# The six digits an authenticator app shows now for the secret (RFC 6238).
totp() {
  local key mac off
  key=$(printf %s "$1" | base32 -d | od -An -v -tx1 | tr -d ' \n')
  mac=$(printf "$(printf '%016x' $(($(date +%s) / 30)) | sed 's/../\\x&/g')" |
    openssl dgst -sha1 -mac HMAC -macopt "hexkey:$key" | awk '{print $NF}')
  off=$((16#${mac:39:1} * 2))
  printf '%06d' $(((16#${mac:off:8} & 0x7fffffff) % 1000000))
}

# ---- people, before the server runs (as an operator does) --------------------------------------
person() { cli admin create "$1" --groups "$2" <<<"$pw"; }
cli admin create root --all-groups <<<"$pw"
for p in documents projects helpdesk hr expenses dashboards; do cli modules install-from "$p"; done
cli modules install "$here/toolbox.toml"
person anna base.user,product.user,crm.user,sales.user,invoicing.user,invoicing.manager,documents.user,projects.user,projects.manager,expenses.user,dashboards.user,dashboards.manager
person ben base.user,hr.user,hr.manager
person carl base.user
person gus helpdesk.agent
person dora base.user,crm.user
person emil base.user,crm.user
cli admin brand configure --name "Fixture Workshop" --message "en=Ask Fay at the front desk"
log "people and packages are in"

"$obop" serve --addr "127.0.0.1:$port" >"$facts.log" 2>&1 &
server=$!
trap 'kill $server 2>/dev/null || true' EXIT
for _ in $(seq 1 300); do
  curl -fsS "$url/readyz" >/dev/null 2>&1 && break
  kill -0 $server 2>/dev/null || { cat "$facts.log" >&2; exit 1; }
  sleep 0.2
done

root=$(sign_in root | jq -er .token)
anna=$(sign_in anna | jq -er .token)
ben=$(sign_in ben | jq -er .token)

# ---- a second factor for the administrator -----------------------------------------------------
begin=$(curl -sS -X POST -H "authorization: Bearer $root" -H 'content-type: application/json' -d '{}' "$url/api/auth/mfa/begin")
totp_secret=$(jq -er .secret <<<"$begin")
confirm=$(curl -sS -X POST -H "authorization: Bearer $root" -H 'content-type: application/json' \
  -d "$(jq -nc --arg c "$(totp "$totp_secret")" '{code:$c}')" "$url/api/auth/mfa/confirm")
recovery=$(jq -ec .recovery_codes <<<"$confirm")

# ---- accounts that are not simply on ------------------------------------------------------------
api "$root" user_account.add '{"id":"fay","password":"first password 01","groups":["base.user"]}' >/dev/null
api "$root" user_account.disable '{"id":"dora"}' >/dev/null
api "$root" user_account.offboard '{"id":"emil"}' >/dev/null

# ---- records in several apps --------------------------------------------------------------------
lovelace=$(make "$anna" party '{"name":"Ada Lovelace","email":"ada@example.com","notes":"Prefers a call in the morning"}')
mill=$(make "$anna" party '{"name":"Old Mill GmbH","email":"office@oldmill.example","tax_id":"DE123456789"}')
lead=$(make "$anna" lead "$(jq -nc --arg p "$mill" '{title:"New milling machine",party_id:$p,contact_name:"Jo Miller",contact_email:"jo@oldmill.example",expected_revenue_minor:1250000}')")
api "$anna" lead.qualify "{\"id\":\"$lead\"}" >/dev/null
product=$(make "$root" product '{"name":"Milling head","sku":"MH-01","list_price_minor":125000,"cost_minor":70000}')
order=$(make "$anna" sale_order "$(jq -nc --arg p "$mill" '{party_id:$p,currency:"EUR"}')")
make "$anna" sale_order_line "$(jq -nc --arg o "$order" --arg p "$product" '{order_id:$o,product_id:$p,description:"Milling head",quantity:2,unit_price_minor:125000}')" >/dev/null
api "$anna" sale_order.confirm "{\"id\":\"$order\"}" >/dev/null
invoice=$(make "$anna" invoice "$(jq -nc --arg p "$mill" '{party_id:$p,currency:"EUR"}')")
make "$anna" invoice_line "$(jq -nc --arg i "$invoice" '{invoice_id:$i,description:"Milling head",quantity:1,unit_price_minor:125000}')" >/dev/null
draft=$(make "$anna" invoice "$(jq -nc --arg p "$lovelace" '{party_id:$p,currency:"EUR"}')")
make "$anna" invoice_line "$(jq -nc --arg i "$draft" '{invoice_id:$i,description:"Advice",quantity:3,unit_price_minor:9000}')" >/dev/null
api "$root" invoice.post "{\"id\":\"$invoice\"}" >/dev/null
printf 'Instructions of the milling head, sheet 1.\n' >"$facts.txt"
blob=$(curl -sS -X POST -H "authorization: Bearer $anna" -H 'content-type: text/plain' \
  --data-binary "@$facts.txt" "$url/api/blobs?field=documents_document.attachment&filename=instructions.txt" | jq -er .id)
rm -f "$facts.txt"
document=$(make "$anna" documents_document "$(jq -nc --arg b "$blob" '{title:"Milling head, instructions",kind:"other",confidentiality:"internal",attachment:$b}')")
project=$(make "$anna" projects_project "$(jq -nc --arg c "$mill" '{name:"Refit of the old mill",customer_id:$c}')")
make "$anna" projects_task "$(jq -nc --arg p "$project" '{title:"Measure the hall",project_id:$p,assignee:"anna"}')" >/dev/null
ticket=$(make "$(sign_in gus | jq -er .token)" helpdesk_ticket '{"subject":"The gate squeaks","requester_name":"Jo Miller","requester_email":"jo@oldmill.example"}')
employee=$(make "$ben" hr_employee '{"name":"Carl Carpenter","job_title":"Carpenter","user":"carl","private_email":"carl@home.example","salary":320000}')
dashboard=$(make "$anna" dashboards_dashboard '{"title":"My week","owner":"anna"}')
tool=$(make "$root" toolbox_tool '{"name":"Torque wrench","shelf":"B2"}')
log "records are in"

# ---- settings, a theme, tokens -------------------------------------------------------------------
settings=$(jq -nc '{theme:{accent:"#7a3cff",mode:"dark",radius:"round"},language:"sv",app_order:["crm","projects","sales"],hidden_apps:["mileage"],instance_name:"Fixture Workshop"}')
api "$root" setting.update "$(jq -nc --arg v "$settings" '{id:"instance",value:$v}')" >/dev/null
agent_of() { # agent_of TOKEN LABEL SCOPES-JSON
  curl -sS -X POST -H "authorization: Bearer $1" -H 'content-type: application/json' \
    -d "$(jq -nc --arg l "$2" --argjson s "$3" '{label:$l,scopes:$s}')" "$url/api/auth/agent-token" | jq -er .token
}
anna_agent=$(agent_of "$anna" "Anna's helper" '["base.user","crm.user","sales.user","invoicing.user","invoicing.manager"]')
root_agent=$(agent_of "$root" "Operations" '["platform.admin","base.user"]')
api "$root" service_account.add '{"id":"webshop","description":"The web shop reads the products","groups":["product.user"]}' >/dev/null
service_key=$(api "$root" service_key.issue '{"account":"webshop","days":180,"label":"shop"}' | jq -er '.value.key')

# ---- proposals that wait for a person ------------------------------------------------------------
plan_of() { jq -er '.plan_id // .value.plan_id' <<<"$1"; }
plan_post=$(plan_of "$(api "$anna_agent" invoice.post "{\"id\":\"$draft\"}")")
plan_groups=$(plan_of "$(api "$root_agent" user_account.set_groups '{"id":"carl","groups":["base.user","crm.user"]}')")
log "proposals wait: $plan_post $plan_groups"

jq -n --arg release "$("$obop" --version | head -1)" --arg made "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg pw "$pw" --arg totp "$totp_secret" --argjson recovery "$recovery" --argjson settings "$settings" \
  --arg party "$lovelace" --arg customer "$mill" --arg lead "$lead" --arg product "$product" --arg order "$order" \
  --arg invoice "$invoice" --arg draft "$draft" --arg blob "$blob" --arg document "$document" --arg project "$project" \
  --arg ticket "$ticket" --arg employee "$employee" --arg dashboard "$dashboard" --arg tool "$tool" \
  --arg anna_agent "$anna_agent" --arg root_agent "$root_agent" --arg service_key "$service_key" \
  --arg plan_post "$plan_post" --arg plan_groups "$plan_groups" --arg anna "$anna" --arg root "$root" \
  '{release:$release, made:$made, secret_key:env.OBOP_SECRET_KEY, password:$pw,
    root:{totp_secret:$totp, recovery_codes:$recovery},
    ids:{party:$party, customer:$customer, lead:$lead, product:$product, order:$order, invoice:$invoice, draft:$draft,
         blob:$blob, document:$document, project:$project, ticket:$ticket, employee:$employee, dashboard:$dashboard, tool:$tool},
    settings:$settings,
    tokens:{anna_session:$anna, root_session:$root, anna_agent:$anna_agent, root_agent:$root_agent, service_key:$service_key},
    plans:{post_invoice:$plan_post, set_groups:$plan_groups}}' >"$facts"
kill $server
wait $server 2>/dev/null || true
trap - EXIT
rm -f "$facts.log"
log "done: $facts"
