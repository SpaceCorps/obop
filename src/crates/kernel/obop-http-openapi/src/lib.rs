//! OpenAPI 3.1 descriptions, so agents and tools can discover the API without reading docs
//! (D31): a fixed one for the control plane, and one generated from the registry for each
//! instance, listing exactly the commands the caller may use.

use obop_brand::Brand;
use obop_commands::ModuleInfo;
use serde_json::{Value as J, json};

/// The length and range limits of a field (D90) as JSON Schema keywords of its input schema:
/// `maxLength` and `minLength`, `minimum` and `maximum`. A decimal is a string, which JSON Schema
/// cannot bound by value, so its bounds are the extensions `x-obop-minimum` and `x-obop-maximum`
/// (the canonical text). The same as the MCP tool schemas.
fn limit_keywords(f: &obop_commands::FieldInfo) -> serde_json::Map<String, J> {
    let mut kw = serde_json::Map::new();
    if let Some(n) = f.max_length {
        kw.insert("maxLength".into(), json!(n));
    }
    if let Some(n) = f.min_length {
        kw.insert("minLength".into(), json!(n));
    }
    let (lo, hi) = if f.kind == "decimal" || f.kind == "date" {
        ("x-obop-minimum", "x-obop-maximum")
    } else {
        ("minimum", "maximum")
    };
    if let Some(b) = f.min {
        kw.insert(lo.into(), obop_mcp::schema::bound_json(b));
    }
    if let Some(b) = f.max {
        kw.insert(hi.into(), obop_mcp::schema::bound_json(b));
    }
    kw
}

fn error_schema() -> J {
    json!({
        "type": "object",
        "required": ["error"],
        "properties": {
            "error": {"type": "string", "description": "What went wrong, in a sentence."},
            "code": {"type": "string", "description": "Stable machine-readable code such as not_found, unauthorized, invalid_input, forbidden, rate_limited, assertion_failed."},
            "hint": {"type": "string", "description": "What to do next."},
            "message": {"type": "string", "description": "Only on a 400 with code assertion_failed (D95): the package author's sentence alone, without the expression that error ends with, for a person to read; a generic sentence when the assertion has no message of its own."},
            "assert_key": {"type": "string", "description": "Only on a 400 with code assertion_failed, and only when the assertion that refused has a key (D52): the key the package gave it, unique in its action, so a client that translates by itself does not have to match the text of error. The text of error is in the language of the request (the lang parameter, then the obop_lang cookie, then Accept-Language) when the package translated the assertion's message for it, else the manifest's own, and in both cases has the manifest's pattern: the message, then (assertion <expression> failed)."},
            "applied": {"type": "string", "enum": ["none", "unknown", "partial"], "description": "Only on a 503 (D74): what became of the request's own changes. none: nothing was changed, repeat the request. unknown: storage_unavailable, a change in flight when the connection broke may or may not have been applied, read before you repeat a write. partial: a change was committed and a step the request needed was refused, do not repeat it blindly. The same word is in the X-Obop-Applied header."}
        }
    })
}

/// The one description of the 503 every operation can answer (D74). The wording is the rule of
/// docs/DEPLOY.md "What a 503 means".
const STORAGE_503: &str = "The store was busy, unreachable or too slow (D74): error is storage_busy, storage_unavailable or storage_timeout, and Retry-After says how many seconds to wait. applied (and the X-Obop-Applied header) says what became of the request's own changes: none (nothing was changed: repeat the request), unknown (storage_unavailable only: a change that was in flight when the connection broke may or may not have been applied: read before you repeat a write) or partial (a change was committed and a step the request needed was refused: do not repeat it blindly, read the records it touched and finish or undo the rest). A request that committed a change and lost only an optional follow-up, such as the read-back of what it wrote, keeps its own answer and is not a 503.";

/// Declare the 503 on every operation of a document: any call that reaches the database can be
/// refused with it, so none may leave it out. An operation that already describes a 503 of its own
/// keeps that text and gains this one.
fn declare_503(paths: &mut serde_json::Map<String, J>) {
    let shared = error_responses()["503"].clone();
    for item in paths.values_mut() {
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        for (method, op) in item.iter_mut() {
            if !matches!(method.as_str(), "get" | "post" | "put" | "patch" | "delete") {
                continue;
            }
            let Some(responses) = op.get_mut("responses").and_then(J::as_object_mut) else {
                continue;
            };
            match responses.get_mut("503") {
                None => {
                    responses.insert("503".into(), shared.clone());
                }
                Some(own) => {
                    let text = format!(
                        "{} Also: {STORAGE_503}",
                        own["description"].as_str().unwrap_or("")
                    );
                    *own = shared.clone();
                    own["description"] = J::from(text);
                }
            }
        }
    }
}

fn error_responses() -> J {
    json!({
        "400": {"description": "The input was rejected; the error says which field and why.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}},
        "401": {"description": "Missing, expired or revoked bearer token.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}},
        "404": {"description": "No such command or record, or it is hidden from this token.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}},
        "503": {"description": STORAGE_503, "headers": {"Retry-After": {"description": "Seconds to wait before trying again.", "schema": {"type": "integer"}}, "X-Obop-Applied": {"description": "none, unknown or partial: what became of the request's own changes (see the response description).", "schema": {"type": "string", "enum": ["none", "unknown", "partial"]}}}, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}}
    })
}

fn bearer() -> J {
    json!({"bearerAuth": {"type": "http", "scheme": "bearer", "description": "A session token from login, or a scoped agent token."}})
}

fn json_body(schema: J) -> J {
    json!({"required": true, "content": {"application/json": {"schema": schema}}})
}

fn ok(schema: J, description: &str) -> J {
    json!({"description": description, "content": {"application/json": {"schema": schema}}})
}

/// The object schema `schema` narrowed to the fields of `shape` (what a command that is written
/// by hand takes): only the properties the shape names stay, and the required fields are the ones
/// it names, none when it names none.
fn shaped(schema: &J, shape: &obop_commands::shapes::Shape) -> J {
    let mut out = schema.clone();
    if let Some(props) = out["properties"].as_object_mut() {
        props.retain(|k, _| shape.takes.contains(&k.as_str()));
    }
    for (field, fewest, most) in shape.lengths {
        if let Some(p) = out["properties"].get_mut(*field).and_then(J::as_object_mut) {
            p.insert("maxLength".into(), json!(most));
            if *fewest > 0 {
                p.insert("minLength".into(), json!(fewest));
            } else {
                p.remove("minLength");
            }
        }
    }
    if shape.requires.is_empty() {
        if let Some(o) = out.as_object_mut() {
            o.remove("required");
        }
    } else {
        out["required"] = json!(shape.requires);
    }
    out
}

/// The answer of `search` can also be a stream (D78 Decision 12): with `Accept:
/// application/x-ndjson`, one JSON object per line.
fn ndjson(mut answer: J) -> J {
    answer["content"]["application/x-ndjson"] = json!({"schema": {
        "type": "object",
        "description": "One line per record, as in rows of the page; then one last line: {\"_stream_end\": N, \"denied\": [..]} (with next_since after an updated_since read) when every row was sent, or {\"_stream_error\": {code, status, body}, \"resume\": CURSOR} when a page failed (search again with the same filter, order and lang and after = CURSOR). A stream without a last line was cut."
    }});
    answer
}

/// The control plane: sign up, sign in, manage instances, plus the public status feeds.
pub fn platform(base: &str) -> J {
    let s = json!([{"bearerAuth": []}]);
    let token = ok(
        json!({"type": "object", "properties": {"token": {"type": "string"}}}),
        "A bearer token.",
    );
    let instance = json!({
        "type": "object",
        "properties": {
            "id": {"type": "string"}, "name": {"type": "string"}, "slug": {"type": "string"},
            "status": {"type": "string", "enum": ["awaiting_payment", "provisioning", "running", "past_due", "suspended", "failed", "deleting"]},
            "url": {"type": "string"}, "error": {"type": "string"}, "phase": {"type": "string", "description": "What the background job is doing right now."},
            "plan": {"type": "string", "enum": ["solo", "team", "business", "trial"]},
            "owner_login": {"type":"boolean","description":"The hosted owner can open this instance through the launch endpoint."},
            "trial_ends_at": {"type": "integer", "description": "When a free trial ends and the instance is deleted, seconds since the epoch; 0 for an instance that is not a trial."},
            "autonomy": {"type": "integer", "minimum": 0, "maximum": 3, "description": "How much the agent does on its own: 0 read only, 1 read and draft, 2 assistant, 3 full."},
            "paid_until": {"type": "integer", "description": "End of the paid period, seconds since the epoch; 0 when unknown."},
            "ai": {"type": "boolean", "description": "The instance has an AI key from the SpaceCorps llmproxy."},
            "billing": {"type": "boolean", "description": "The instance has a subscription, so the billing portal exists. On a free trial: a payment for it is on its way."},
            "payment": {"type": "string", "enum": ["", "due", "on_its_way"], "description": "What is to be paid now: due (the instance itself, or the change to pending_plan; POST /api/platform/instances/{id}/pay gives the page), on_its_way (paid by a way that takes days, or billed with the next invoice), or empty."},
            "pending_plan": {"type": "string", "enum": ["", "solo", "team", "business"], "description": "The plan the instance moves to when its payment arrives; empty when none waits. On a free trial: the plan that is being paid for."}
        }
    });
    let to_pay = |what: &str| {
        ok(
            json!({"allOf": [{"$ref": "#/components/schemas/Instance"}, {"type": "object", "properties": {"pay_url": {"type": ["string", "null"], "description": "Stripe's page where it is paid now; null when nothing is to be paid by hand."}}}]}),
            what,
        )
    };
    let creds = json_body(
        json!({"type": "object", "required": ["email", "password"], "properties": {"email": {"type": "string", "format": "email"}, "password": {"type": "string", "minLength": 12}}}),
    );
    let mut doc = json!({
        "openapi": "3.1.0",
        "info": {
            "title": "obop control plane API",
            "version": obop_types::CORE_VERSION,
            "description": "Sign up, create your own obop instance, watch its setup, and delete it. Each instance then has its own API, described at /api/openapi.json on the instance. Errors are JSON with error, code and hint. A 503 with a Retry-After header (storage_busy, storage_unavailable, storage_timeout) means the database could not serve the request; its applied field says what became of the request's own changes (none: repeat it; unknown: after storage_unavailable, read before you repeat a write; partial: a step was refused after a change committed, do not repeat it blindly). Every operation can answer it; try again after Retry-After seconds."
        },
        "servers": [{"url": base}],
        "paths": {
            "/api/platform/signup": {"post": {"operationId": "signup", "summary": "Create an account (five sign-ups an hour for each client address)", "requestBody": creds.clone(), "responses": {"200": token.clone(), "400": error_responses()["400"].clone(), "429": {"description": "Too many sign-ups from this address. In an hour: try again after the seconds in Retry-After. In a minute or at once, with the wrong sign-ins of the address: try again in a minute, no Retry-After.", "headers": {"Retry-After": {"description": "Seconds until the sign-up may be tried again.", "schema": {"type": "integer"}}}, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}}}}},
            "/api/platform/login": {"post": {"operationId": "login", "summary": "Sign in", "requestBody": creds, "responses": {"200": token, "401": error_responses()["401"].clone()}}},
            "/api/platform/login/mfa": {"post": {"operationId": "loginMfa", "summary": "Second sign-in step for an account with two-factor on: mfa_token plus code or recovery_code", "requestBody": json_body(json!({"type": "object", "required": ["mfa_token"], "properties": {"mfa_token": {"type": "string"}, "code": {"type": "string"}, "recovery_code": {"type": "string"}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"token": {"type": "string"}}}), "A session token."), "401": error_responses()["401"].clone(), "429": {"description": "Too many wrong codes."}}}},
            "/api/platform/mfa": {"get": {"operationId": "mfaStatus", "summary": "Optional TOTP two-factor of your own account: status. Also POST /api/platform/mfa/begin, /confirm, /disable and /recovery, as on an instance (/api/auth/mfa/*)", "security": s.clone(), "responses": {"200": {"description": "enabled, pending, recovery_remaining."}, "401": error_responses()["401"].clone()}}},
            "/api/platform/me": {"get": {"operationId": "me", "summary": "The signed-in account", "security": s.clone(), "responses": {"200": ok(json!({"type": "object", "properties": {"email": {"type": "string"}, "password": {"type": "boolean", "description": "False for an external account without a password."}, "owner_login": {"type":"boolean","description":"When true, a new instance can be opened from the dashboard without choosing an administrator password."}, "provider": {"type":"string","enum":["google","microsoft"]}}}), "The account."), "401": error_responses()["401"].clone()}}},
            "/api/platform/instances": {
                "get": {"operationId": "listInstances", "summary": "Your instances", "security": s.clone(), "responses": {"200": ok(json!({"type": "object", "properties": {"instances": {"type": "array", "items": {"$ref": "#/components/schemas/Instance"}}}}), "Your instances."), "401": error_responses()["401"].clone()}},
                "post": {"operationId": "createInstance", "summary": "Create an instance (returns at once; poll the list for status and phase)", "security": s.clone(), "requestBody": json_body(json!({"type": "object", "required": ["name"], "properties": {"name": {"type": "string", "minLength": 3, "maxLength": 30}, "plan": {"type": "string", "enum": ["solo", "team", "business", "trial"], "description": "Defaults to trial on a trial-only server and solo otherwise."}, "industry": {"type": "string", "description": "Optional industry key from /industries/ for a trial, for example book-store. Installs the listed apps and their dependencies once."}, "admin_password": {"type": "string", "minLength": 12, "description": "Direct sign-in password for external accounts. Required only when GET /api/platform/me returns password: false without owner_login: true. Ignored for accounts with a password."}, "autonomy": {"description": "0 to 3, or read_only, draft, assistant (default) or full", "oneOf": [{"type": "integer", "minimum": 0, "maximum": 3}, {"type": "string"}]}}})), "responses": {"202": ok(json!({"$ref": "#/components/schemas/Instance"}), "Provisioning started."), "400": error_responses()["400"].clone(), "401": error_responses()["401"].clone()}}
            },
            "/api/platform/instances/{id}/launch": {"post":{"operationId":"launchInstance","summary":"One-use form POST for a hosted owner to open their running back office. Expires in 60 seconds.","security":s.clone(),"parameters":[{"name":"id","in":"path","required":true,"schema":{"type":"string"}}],"responses":{"200":ok(json!({"type":"object","properties":{"action":{"type":"string"},"ticket":{"type":"string"}}}),"Destination and signed ticket for this browser."),"401":error_responses()["401"].clone(),"404":{"description":"Instance not available for launch."}}}},
            "/api/platform/instances/{id}/delete": {"post": {"operationId": "deleteInstance", "summary": "Delete an instance (returns at once with status deleting)", "security": s.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "responses": {"202": ok(json!({"$ref": "#/components/schemas/Instance"}), "Teardown started."), "404": error_responses()["404"].clone(), "401": error_responses()["401"].clone()}}},
            "/api/platform/plans": {"get": {"operationId": "plans", "summary": "The hosted plans (D110, proposed: not offered or charged): price in EUR per month (no VAT is added), the most instances an account may hold (each billed as its own subscription), the AI allowance as a USD cap a month (it starts again on the 1st of each month at 00:00 UTC) and about that many tokens, the models on the key and the rate limit. Public", "responses": {"200": {"description": "{plans: [{id, name, price_eur, currency, interval, instances, ai_cap_usd, approx_tokens, models, rpm}], google and microsoft: whether each sign-in provider is offered, billing: whether this control plane has Stripe set up, so that a new instance waits for its payment (false: instances are made without one), trial: the free trial that is offered or null, plans_open: whether one of the plans can be chosen now}"}}}},
            "/api/platform/google/start": {"get": {"operationId": "googleStart", "summary": "Begin Continue with Google: a 303 to Google's sign-in page (scopes openid and email, PKCE, a nonce), with a cookie that ties the sign-in to this browser. For a navigation of a browser, not for scripts. Offered when the operator set it up (the plans reply says google: true). Sixty in ten minutes for each client address", "responses": {"303": {"description": "To Google; to the same address at the site's own name when the browser is at another one; or back to /app/ with #google_error=limited or #google_error=unavailable (also when it is not set up)."}, "400": {"description": "Not a navigation of a browser."}}}},
            "/api/platform/google/callback": {"get": {"operationId": "googleCallback", "summary": "Where Google sends the browser back. A navigation is always answered with a 303 to /app/ with #google=<one-time code>, #google_confirm=<one-time proof> (after /google/confirm) or #google_error=<cancelled|unavailable|failed|exists|another|limited|address|unverified|not_yours>: never a session, an address or a text of Google's in the address. An identity is bound to an account it made, never to an account that exists (exists: one with a password; another: one made with a different identity). Not for scripts", "responses": {"303": {"description": "Back to the sign-up app."}, "400": {"description": "Not a navigation of a browser."}}}},
            "/api/platform/google/exchange": {"post": {"operationId": "googleExchange", "summary": "Spend the one-time code of #google=<code>, once and within a minute, with the cookie that came with the code to the browser that signed in. Answers as login does: a session token, or mfa_required with an mfa_token for an account that has two-factor on", "requestBody": json_body(json!({"type": "object", "required": ["code"], "properties": {"code": {"type": "string"}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"token": {"type": "string"}}}), "A session token."), "401": error_responses()["401"].clone(), "404": {"description": "Continue with Google is not set up."}}}},
            "/api/platform/stripe/webhook": {"post": {"operationId": "stripeWebhook", "summary": "Stripe's webhook (checkout.session.completed, checkout.session.async_payment_succeeded, checkout.session.async_payment_failed, and the events of invoices and subscriptions listed in docs/DEPLOY.md). The raw body is checked against the Stripe-Signature header. An event only says where to look: what is so now is read from Stripe. An event id is written down after the event was applied; an id that was applied is answered 200 and ignored. An event that found nothing to apply to (an instance this control plane does not know, a test event for a live key or the reverse) is answered 200 as well and its id is not written down, so sending it again once the cause is gone applies it. Not for people", "responses": {"200": {"description": "Received. It does not say that the event changed something."}, "400": {"description": "The signature or the body is not valid."}, "404": {"description": "Billing is not set up."}, "503": {"description": "The database is busy; Stripe retries."}}}},
            "/api/platform/instances/{id}/billing-portal": {"post": {"operationId": "billingPortal", "summary": "A Stripe customer portal address for the instance's subscription (payment method, invoices, cancel)", "security": s.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "responses": {"200": ok(json!({"type": "object", "properties": {"url": {"type": "string"}}}), "The portal address."), "400": error_responses()["400"].clone(), "404": error_responses()["404"].clone(), "401": error_responses()["401"].clone()}}},
            "/api/platform/instances/{id}/plan": {"post": {"operationId": "changePlan", "summary": "Move an instance to another plan: the subscription and the AI key follow. Works only while the instance is running with its payments up to date. While billing is on (the plans reply says billing: true), an instance that has no subscription is refused. A cheaper plan counts at once. A dearer one is invoiced at once and counts when that invoice is paid: when the card needs the person, the instance stays on its plan with pending_plan set and pay_url is the page to pay it on. Choosing the plan the instance is on takes a waiting change back. The account's instance count must fit the new plan", "security": s.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "requestBody": json_body(json!({"type": "object", "required": ["plan"], "properties": {"plan": {"type": "string", "enum": ["solo", "team", "business"]}}})), "responses": {"200": to_pay("The instance, on its new plan or waiting for the payment of the change."), "400": error_responses()["400"].clone(), "404": error_responses()["404"].clone(), "401": error_responses()["401"].clone()}}},
            "/api/platform/instances/{id}/pay": {"post": {"operationId": "payInstance", "summary": "Where to pay what the instance waits for: the open Checkout page of an instance that was not paid for, a new page when that one is over, or the invoice of a change of plan. A payment that came meanwhile starts the instance and gives no address. Refused while a payment is on its way (a bank debit takes days)", "security": s.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "responses": {"200": to_pay("The instance, and the page to pay on."), "400": error_responses()["400"].clone(), "404": error_responses()["404"].clone(), "401": error_responses()["401"].clone()}}},
            "/api/platform/instances/{id}/subscribe": {"post": {"operationId": "subscribe", "summary": "Turn a free trial into a plan in place: answers the address of Stripe's payment page, which takes the payment for an hour. The instance and its data stay as they are; its end is cleared when Stripe confirms the payment, and a payment that never comes leaves the trial as it was. Only a running trial, and only where billing is set up (the plans reply says billing: true)", "security": s.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "requestBody": json_body(json!({"type": "object", "required": ["plan"], "properties": {"plan": {"type": "string", "enum": ["solo", "team", "business"]}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"checkout_url": {"type": "string"}}}), "The address of the payment page."), "400": error_responses()["400"].clone(), "404": error_responses()["404"].clone(), "401": error_responses()["401"].clone()}}},
            "/api/platform/instances/{id}/ai-usage": {"get": {"operationId": "aiUsage", "summary": "What the instance has used of this month's AI allowance, from the llmproxy", "security": s.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "responses": {"200": ok(json!({"type": "object", "properties": {"spend_usd": {"type": "number"}, "cap_usd": {"type": "number"}, "approx_tokens_used": {"type": "integer"}, "approx_tokens_cap": {"type": "integer"}, "resets_at": {"type": ["string", "null"]}}}), "The allowance."), "400": error_responses()["400"].clone(), "404": error_responses()["404"].clone(), "401": error_responses()["401"].clone()}}},
            "/api/releases": {"get": {"operationId": "releases", "summary": "The published core releases (D63): version, notes, image, min_from and a SHA-256 digest each. Public; instances read it when an administrator checks for updates", "responses": {"200": {"description": "{releases: [...]}"}}}},
            "/api/platform/update/status": {"get": {"operationId": "updateStatus", "summary": "State of an instance's update. Authenticated with the instance's update token (obu_...), which opens nothing else", "security": s.clone(), "responses": {"200": {"description": "state idle|running|succeeded|failed|rolled_back, phase, target, from, image, error, can_rollback."}, "401": error_responses()["401"].clone()}}},
            "/api/platform/update/start": {"post": {"operationId": "updateStart", "summary": "Ask to be moved to a published release. Only a published version can be named (no image field); one request at a time, rate limited", "security": s.clone(), "requestBody": json_body(json!({"type": "object", "required": ["version"], "properties": {"version": {"type": "string"}, "from_version": {"type": "string"}}})), "responses": {"200": {"description": "Started; poll the status."}, "401": error_responses()["401"].clone(), "409": {"description": "An update is already running or the instance already runs this release."}, "429": {"description": "Too many requests."}}}},
            "/api/platform/update/rollback": {"post": {"operationId": "updateRollback", "summary": "Ask to go back to the image before the last update", "security": s.clone(), "responses": {"200": {"description": "Started; poll the status."}, "401": error_responses()["401"].clone(), "409": {"description": "Busy."}}}},
            "/status/api/v2/summary.json": {"get": {"operationId": "statusSummary", "summary": "Service status (Atlassian Statuspage v2 shape)", "responses": {"200": {"description": "Status summary."}}}},
            "/status/api/v2/components.json": {"get": {"operationId": "statusComponents", "summary": "Component statuses", "responses": {"200": {"description": "Components."}}}},
            "/status/api/v2/incidents.json": {"get": {"operationId": "statusIncidents", "summary": "Incidents", "responses": {"200": {"description": "Incidents."}}}}
        },
        "components": {"securitySchemes": bearer(), "schemas": {"Error": error_schema(), "Instance": instance}}
    });
    if let Some(paths) = doc["paths"].as_object_mut() {
        paths.extend(account_end(&s));
        for action in ["start", "callback", "exchange", "confirm", "delete-account"] {
            let item = &paths[&format!("/api/platform/google/{action}")];
            let mut microsoft = item.clone();
            for method in ["get", "post"] {
                if let Some(op) = microsoft.get_mut(method) {
                    for key in ["operationId", "summary"] {
                        if let Some(text) = op[key].as_str() {
                            op[key] = J::from(
                                text.replace("google", "microsoft")
                                    .replace("Google", "Microsoft")
                                    .replace("openid and email", "openid, profile and email"),
                            );
                        }
                    }
                    for status in ["303", "404"] {
                        if let Some(text) = op["responses"][status]["description"].as_str() {
                            op["responses"][status]["description"] = J::from(
                                text.replace("google", "microsoft")
                                    .replace("Google", "Microsoft"),
                            );
                        }
                    }
                }
            }
            paths.insert(format!("/api/platform/microsoft/{action}"), microsoft);
        }
        declare_503(paths);
    }
    doc
}

/// The paths of the control plane that end an account (D115).
fn account_end(security: &J) -> serde_json::Map<String, J> {
    let gone = ok(
        json!({"type": "object", "properties": {
            "deleted": {"type": "boolean", "description": "The account is gone already."},
            "instances": {"type": "integer", "description": "How many of its instances have to be taken down first."}}}),
        "Deleted, or on its way.",
    );
    let body = |first: &str| {
        json_body(
            json!({"type": "object", "required": [first], "properties": {
            first: {"type": "string"}, "code": {"type": "string"}, "recovery_code": {"type": "string"}}}),
        )
    };
    let answers = json!({"200": gone, "400": error_responses()["400"].clone(), "401": error_responses()["401"].clone(),
        "429": {"description": "Too many wrong passwords or codes; wait a minute."}});
    let mut with_google = answers.clone();
    with_google["404"] = json!({"description": "Continue with Google is not set up."});
    [
        (
            "/api/platform/account/delete",
            json!({"post": {"operationId": "deleteAccount", "summary": "Delete your account and everything it has, for good: the instances with their data, then the account. Asks for the password again, and for code or recovery_code when two-factor is on. Every session ends at once and nobody can sign in to the account any more; the account itself goes when its last instance is gone, which takes minutes", "security": security, "requestBody": body("password"), "responses": answers}}),
        ),
        (
            "/api/platform/google/confirm",
            json!({"get": {"operationId": "googleConfirm", "summary": "Continue with Google once more, for a person who is signed in and wants what cannot be taken back. Ends at /app/#google_confirm=<code> (proof for ten minutes that the person was there, and no sign-in) or /app/#google_error=<word>. Makes no account. For a browser, not for a client", "responses": {"303": {"description": "To Google, or to the sign-up app with the word of the failure."}, "400": {"description": "Not a navigation of a browser."}}}}),
        ),
        (
            "/api/platform/google/delete-account",
            json!({"post": {"operationId": "deleteAccountWithGoogle", "summary": "As deleteAccount, for an account that signs in with Google and has no password: proof is the code of #google_confirm=<code>, sent with the cookie that came with it", "security": security, "requestBody": body("proof"), "responses": with_google}}),
        ),
    ]
    .into_iter()
    .map(|(path, item)| (path.to_string(), item))
    .collect()
}

fn kind_schema(kind: &str, options: Option<&[String]>, to: Option<&str>) -> J {
    match kind {
        "number" | "money" => {
            json!({"type": "integer", "description": if kind == "money" { "Minor currency units (cents); never a float." } else { "An integer." }})
        }
        "bool" => json!({"type": "boolean"}),
        "date" => json!({"type": "string", "format": "date"}),
        "select" => json!({"type": "string", "enum": options.unwrap_or(&[])}),
        "ref" => {
            json!({"type": "string", "description": format!("The id of a {} record.", to.unwrap_or("referenced"))})
        }
        "longtext" => json!({"type": "string"}),
        "image" | "file" => json!({
            "type": "string",
            "pattern": "^[0-9a-f]{64}$",
            "description": "A blob id: the SHA-256 of an uploaded object. Upload with POST /api/blobs?field=model.field and use the returned id. Reads return the id and metadata, never the bytes."
        }),
        _ => json!({"type": "string"}),
    }
}

/// The instance API for one caller. `modules` is what that caller may see (empty when anonymous).
pub fn instance(base: &str, modules: &[ModuleInfo]) -> J {
    let sec = json!([{"bearerAuth": []}]);
    let mut paths = serde_json::Map::new();
    paths.insert(
        "/api/auth/login".into(),
        json!({"post": {"operationId": "login", "summary": "Sign in", "requestBody": json_body(json!({"type": "object", "required": ["username", "password"], "properties": {"username": {"type": "string"}, "password": {"type": "string"}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"token": {"type": "string"}, "mfa_required": {"type": "boolean", "description": "True when a second factor is needed: no token, post mfa_token and a code to /api/auth/login/mfa."}, "mfa_token": {"type": "string", "description": "Single purpose, valid 5 minutes, at most 5 attempts."}, "mfa_enrolment_required": {"type": "boolean", "description": "The session may only set up two-factor authentication."}}}), "A session token, or the demand for a second factor."), "401": error_responses()["401"].clone()}}}),
    );
    paths.insert(
        "/api/auth/setup".into(),
        json!({
            "get": {"operationId": "setupStatus", "summary": "Whether this instance has no account yet, so the first administrator can be created with a set-up code (D96)", "description": "No sign-in. Never returns a code. 404 when the server runs with --dev-auth.", "responses": {"200": ok(json!({"type": "object", "required": ["open"], "properties": {"open": {"type": "boolean", "description": "No account exists. False for good once any account exists."}, "code_active": {"type": "boolean", "description": "A set-up code printed in a server log in the last 60 minutes is in force."}, "needs_secret_key": {"type": "boolean", "description": "The server key is not set: set-up is refused until it is."}}}), "The state of the set-up page."), "404": error_responses()["404"].clone()}},
            "post": {"operationId": "setupComplete", "summary": "Create the first administrator of an empty instance with the set-up code from the server log (D96)", "description": "Not a command of the catalogue and no MCP form: no principal exists before the first account. Checks, in this order: an account exists (409 setup_closed), no server key (503 setup_needs_secret_key), 10 attempts in 10 minutes per address and 60 an hour in all (429 with Retry-After), the code (403 setup_code_invalid, one answer for a wrong, expired, used or missing code), the input (400). The answer is the one of POST /api/auth/login: a session limited to two-factor enrolment where the policy requires it.", "requestBody": json_body(json!({"type": "object", "required": ["code", "username", "password"], "properties": {"code": {"type": "string", "description": "The set-up code printed in the server log at start; spaces, hyphens and case do not matter."}, "username": {"type": "string"}, "password": {"type": "string", "description": "At least 12 characters."}, "instance_name": {"type": "string", "description": "Optional: the name of the instance, written to the brand before the account, so the authenticator app shows it."}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"token": {"type": "string"}, "mfa_enrolment_required": {"type": "boolean"}}}), "A session token, as from POST /api/auth/login."), "400": error_responses()["400"].clone(), "403": {"description": "The set-up code is not right, or it has run out."}, "404": error_responses()["404"].clone(), "409": {"description": "An account exists: set-up is closed for good."}, "429": {"description": "Too many attempts; see Retry-After."}, "503": {"description": "No server key, or the store did not answer."}}}
        }),
    );
    let code_body = json_body(
        json!({"type": "object", "properties": {"code": {"type": "string", "description": "The 6-digit code of the authenticator app."}, "recovery_code": {"type": "string", "description": "A single-use recovery code instead of the code."}}}),
    );
    paths.insert(
        "/api/auth/login/mfa".into(),
        json!({"post": {"operationId": "loginMfa", "summary": "Second sign-in step: exchange an mfa_token and a code for a session", "requestBody": json_body(json!({"type": "object", "required": ["mfa_token"], "properties": {"mfa_token": {"type": "string"}, "code": {"type": "string"}, "recovery_code": {"type": "string"}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"token": {"type": "string"}}}), "A session token."), "401": error_responses()["401"].clone(), "429": {"description": "Too many wrong codes."}}}}),
    );
    paths.insert(
        "/api/auth/mfa".into(),
        json!({"get": {"operationId": "mfaStatus", "summary": "Two-factor status of the signed-in person (a human session only; an agent token gets 404)", "security": sec.clone(), "responses": {"200": {"description": "enabled, pending, recovery_remaining, limited, require_admins, require_all."}}}}),
    );
    paths.insert(
        "/api/auth/mfa/begin".into(),
        json!({"post": {"operationId": "mfaBegin", "summary": "Start enrolment: returns a base32 secret and an otpauth:// URI; nothing is active yet", "security": sec.clone(), "responses": {"200": {"description": "secret, uri."}, "503": {"description": "The server has no OBOP_SECRET_KEY."}}}}),
    );
    paths.insert(
        "/api/auth/mfa/confirm".into(),
        json!({"post": {"operationId": "mfaConfirm", "summary": "Activate two-factor with a valid code; returns 10 recovery codes, shown once", "security": sec.clone(), "requestBody": json_body(json!({"type": "object", "required": ["code"], "properties": {"code": {"type": "string"}}})), "responses": {"200": {"description": "recovery_codes."}, "401": error_responses()["401"].clone()}}}),
    );
    paths.insert(
        "/api/auth/mfa/disable".into(),
        json!({"post": {"operationId": "mfaDisable", "summary": "Turn two-factor off: needs the password and a current code or a recovery code", "security": sec.clone(), "requestBody": code_body.clone(), "responses": {"200": {"description": "Turned off."}, "401": error_responses()["401"].clone()}}}),
    );
    paths.insert(
        "/api/auth/mfa/recovery".into(),
        json!({"post": {"operationId": "mfaRecovery", "summary": "Replace the recovery codes: needs the password and a current code or a recovery code", "security": sec.clone(), "requestBody": code_body, "responses": {"200": {"description": "recovery_codes."}, "401": error_responses()["401"].clone()}}}),
    );
    paths.insert(
        "/api/auth/mfa/reset".into(),
        json!({"post": {"operationId": "mfaReset", "summary": "platform.admin removes another person's two-factor (audited; never your own)", "security": sec.clone(), "requestBody": json_body(json!({"type": "object", "required": ["user"], "properties": {"user": {"type": "string"}}})), "responses": {"200": {"description": "Reset."}, "404": error_responses()["404"].clone()}}}),
    );
    paths.insert(
        "/api/auth/agent-token".into(),
        json!({"post": {"operationId": "issueAgentToken", "summary": "A signed-in human issues a scoped agent token", "security": sec.clone(), "requestBody": json_body(json!({"type": "object", "required": ["scopes"], "properties": {"scopes": {"type": "array", "items": {"type": "string"}, "description": "Permission groups by name, each one the issuer holds; an administrator may name any registered group. Never `*`."}, "label": {"type": "string"}}})), "responses": {"200": ok(json!({"type": "object", "properties": {"token": {"type": "string"}}}), "The token, shown once."), "400": error_responses()["400"].clone()}}}),
    );
    paths.insert(
        "/api/auth/agent-tokens".into(),
        json!({"get": {"operationId": "listAgentTokens", "summary": "The agent tokens the signed-in human issued that still work, and the groups they may put on a new one", "security": sec.clone(), "responses": {"200": ok(json!({"type": "object", "properties": {"tokens": {"type": "array", "items": {"type": "object", "properties": {"id": {"type": "string"}, "label": {"type": "string"}, "scopes": {"type": "array", "items": {"type": "string"}}, "created_at": {"type": "integer", "description": "Unix seconds."}, "expires_at": {"type": ["integer", "null"], "description": "Unix seconds when the token ends by itself (90 days after it was made by an account bound to a Microsoft identity); null when it has no end of its own."}}}}, "delegable": {"type": "array", "items": {"type": "string"}, "description": "Permission groups the caller may delegate: their own, and every registered group for an administrator."}}}), "The tokens (never a token itself) and the groups."), "401": error_responses()["401"].clone(), "404": error_responses()["404"].clone()}}}),
    );
    paths.insert(
        "/api/auth/agent-tokens/{id}/revoke".into(),
        json!({"post": {"operationId": "revokeAgentToken", "summary": "End one agent token the signed-in human issued", "security": sec.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}], "responses": {"200": ok(json!({"type": "object", "properties": {"revoked": {"type": "boolean"}}}), "Revoked."), "401": error_responses()["401"].clone(), "404": error_responses()["404"].clone()}}}),
    );
    paths.insert(
        "/api/meta".into(),
        json!({"get": {"operationId": "meta", "summary": "Modules, models, readable fields and actions this token may use", "security": sec.clone(), "responses": {"200": {"description": "The metadata."}, "401": error_responses()["401"].clone()}}}),
    );
    paths.insert(
        "/api/approve/{plan_id}".into(),
        json!({"post": {"operationId": "approvePlan", "summary": "A human approves a plan an agent proposed", "security": sec.clone(), "parameters": [{"name": "plan_id", "in": "path", "required": true, "schema": {"type": "string"}}], "responses": {"200": {"description": "The plan ran."}, "404": error_responses()["404"].clone()}}}),
    );
    paths.insert(
        "/api/blobs".into(),
        json!({"post": {"operationId": "uploadBlob", "summary": "Upload an image or file for an image/file field (D60)", "description": "Send the bytes as the request body with their Content-Type (the type is checked against the content, never trusted). `field` names the target as model.field; the caller needs write access to it. Images are decoded and re-encoded (metadata removed); SVG is refused. Returns the blob id to store in the field. Rate limited per principal.", "security": sec.clone(), "parameters": [{"name": "field", "in": "query", "required": true, "schema": {"type": "string", "example": "product.image"}}, {"name": "filename", "in": "query", "required": false, "schema": {"type": "string"}}], "requestBody": {"required": true, "content": {"application/octet-stream": {"schema": {"type": "string", "format": "binary"}}}}, "responses": {"201": ok(json!({"type": "object", "properties": {"id": {"type": "string"}, "content_type": {"type": "string"}, "size": {"type": "integer"}, "width": {"type": "integer"}, "height": {"type": "integer"}}}), "The stored blob."), "400": error_responses()["400"].clone(), "401": error_responses()["401"].clone(), "413": {"description": "Larger than the field allows."}, "415": {"description": "Not an accepted type, or the content is not what the Content-Type says."}, "429": {"description": "Too many uploads."}}}}),
    );
    paths.insert(
        "/api/blobs/{id}".into(),
        json!({"get": {"operationId": "downloadBlob", "summary": "Download a stored image or file (D60)", "description": "Allowed to a signed-in user who may read a record that holds the blob (or who just uploaded it). Agents get 404: they work with ids and metadata. `w` asks for a cached thumbnail of 320, 640, 960 or 1280 pixels. `model`, `record` and `field` together name the record the download comes from: identical bytes are stored once, so the file is then named as that record holds it, when the caller can read it. Strong ETag; files are sent as attachments.", "security": sec.clone(), "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string", "pattern": "^[0-9a-f]{64}$"}}, {"name": "w", "in": "query", "required": false, "schema": {"type": "integer", "enum": [320, 640, 960, 1280]}}, {"name": "model", "in": "query", "required": false, "schema": {"type": "string"}}, {"name": "record", "in": "query", "required": false, "schema": {"type": "string"}}, {"name": "field", "in": "query", "required": false, "schema": {"type": "string"}}], "responses": {"200": {"description": "The bytes."}, "304": {"description": "Not modified."}, "401": error_responses()["401"].clone(), "404": error_responses()["404"].clone()}}}),
    );
    let mut schemas = serde_json::Map::new();
    schemas.insert("Error".into(), error_schema());
    schemas.insert(
        "ApprovalRequired".into(),
        json!({"type": "object", "properties": {"approval_required": {"type": "boolean"}, "plan_id": {"type": "string"}}, "description": "An agent may only propose this step: a person approves or rejects the plan on the Approvals page of the back office (POST /api/plan/approve or /api/plan/reject); the agent asks POST /api/plan/get what became of it."}),
    );
    for m in modules {
        for model in &m.models {
            let name = &model.name;
            let mut props = serde_json::Map::new();
            let mut required = Vec::new();
            // The limits of the fields (D90) are keywords of the input schemas only: a record that was
            // stored before a limit was lowered still has to validate as a response.
            let mut limit_kw: std::collections::HashMap<String, serde_json::Map<String, J>> =
                Default::default();
            for f in &model.fields {
                let options: Vec<String> = f.options.iter().map(|o| o.to_string()).collect();
                let mut sch = match f.kind {
                    // A typed model's dates hold `infinity` and years that no JSON Schema `format`
                    // allows (D104, OR-47 (e)).
                    "date" | "datetime" if f.wide_range => json!({"type": "string"}),
                    // Exact decimals travel as strings (D72), never as JSON numbers.
                    "decimal" => json!({
                        "type": "string",
                        "pattern": f.decimal_pattern(),
                        "example": f.decimal_example(),
                    }),
                    "datetime" => json!({
                        "type": "string",
                        "format": "date-time",
                        "example": "2026-03-29T01:30:00.000000Z",
                    }),
                    // The kinds of D104 Decision 2.
                    "numeric" => json!({"type": "string", "example": "1.50"}),
                    "json" => json!({}),
                    "text_list" => json!({"type": "array", "items": {"type": ["string", "null"]}}),
                    _ => kind_schema(
                        f.kind,
                        (!options.is_empty()).then_some(options.as_slice()),
                        f.to,
                    ),
                };
                let desc = if f.personal_data && withheld_from_agents(f.class) {
                    format!(
                        "{} (personal data of a sensitive class: not given to agents at all)",
                        f.description
                    )
                } else if f.personal_data {
                    format!("{} (personal data: agents see it masked)", f.description)
                } else {
                    f.description.to_string()
                };
                let mut desc = desc;
                match f.kind {
                    "decimal" => desc.push_str(&format!(
                        " (an exact decimal as a string, never a JSON number: at most {} digits, {} after the point; answers always carry exactly {} fractional digits and input with more is refused{})",
                        f.precision.unwrap_or(0),
                        f.scale.unwrap_or(0),
                        f.scale.unwrap_or(0),
                        f.round.map_or(String::new(), |r| format!(
                            ", except in bulk_create and obop import, which round with {r}"
                        )),
                    )),
                    "date" if f.wide_range => desc.push_str(
                        " (a calendar date from 4714-11-24 BC to 5874897-12-31, or infinity or -infinity, in the form PostgreSQL writes it: 2026-03-29, 0044-03-15 BC, 10000-01-01, a year of four digits at least and ' BC' after a year before 1 AD)",
                    ),
                    "datetime" if f.wide_range => desc.push_str(
                        " (an instant from 4714-11-24 BC to 294276-12-31, or infinity or -infinity: send RFC 3339 with an explicit offset or Z, a year of four to six digits, and ' BC' after the instant for a year before 1 AD; answers are UTC, always YYYY-MM-DDTHH:MM:SS.ffffffZ with the same year and era rules; microsecond precision)",
                    ),
                    "datetime" => desc.push_str(
                        " (an instant with microsecond precision: send RFC 3339 with an explicit offset or Z; answers are UTC, always YYYY-MM-DDTHH:MM:SS.ffffffZ; no leap second, years 0001 to 9999)",
                    ),
                    "numeric" => desc.push_str(
                        " (PostgreSQL's unconstrained numeric as a string, never a JSON number: each value keeps its own scale; NaN, Infinity and -Infinity are values; it compares as a number)",
                    ),
                    "json" => desc.push_str(" (any JSON value; it cannot be filtered or ordered)"),
                    "text_list" => desc.push_str(
                        " (a list of strings, each of which may be null; it cannot be filtered or ordered)",
                    ),
                    _ => {}
                }
                if f.computed {
                    desc.push_str(" (computed when read; read-only)");
                    sch["readOnly"] = J::from(true);
                }
                if f.sequence {
                    desc.push_str(" (a number the system assigns; read-only)");
                    sch["readOnly"] = J::from(true);
                }
                desc.push_str(&f.limits_note);
                limit_kw.insert(f.name.to_string(), limit_keywords(f));
                if f.unique
                    && !f.sequence
                    && !obop_commands::shapes::unique_is_only_an_index(name, f.name)
                {
                    desc.push_str(" (unique)");
                }
                if f.governed {
                    desc.push_str(" (moves only through the model's actions)");
                }
                sch["description"] = J::from(desc);
                props.insert(f.name.to_string(), sch);
                if f.required && !f.computed {
                    required.push(f.name.to_string());
                }
            }
            let rec =
                json!({"type": "object", "properties": props, "description": model.description});
            // Computed and numbered fields appear in records but are not accepted as input.
            let input_props: serde_json::Map<String, J> = props
                .iter()
                .filter(|(_, v)| v.get("readOnly") != Some(&J::from(true)))
                .map(|(k, v)| {
                    let mut v = v.clone();
                    for (kw, value) in limit_kw.get(k).into_iter().flatten() {
                        v[kw] = value.clone();
                    }
                    (k.clone(), v)
                })
                .collect();
            schemas.insert(name.clone(), rec.clone());
            let op = |id: &str, summary: &str, body: Option<J>, resp: J| {
                // The 503 is not listed here: `declare_503` adds it to every operation once.
                let mut o = json!({"operationId": format!("{name}.{id}"), "summary": summary, "tags": [m.name.clone()], "security": sec.clone(), "responses": {"200": resp, "202": ok(json!({"$ref": "#/components/schemas/ApprovalRequired"}), "Proposed; needs a human to approve."), "400": error_responses()["400"].clone(), "401": error_responses()["401"].clone(), "404": error_responses()["404"].clone()}});
                if let Some(b) = body {
                    o["requestBody"] = b;
                }
                json!({"post": o})
            };
            let rows = ok(
                json!({"type": "object", "properties": {"value": {"type": "array", "items": {"$ref": format!("#/components/schemas/{name}")}}, "denied": {"type": "array", "items": {"type": "string"}}}}),
                "Records.",
            );
            let one = ok(
                json!({"type": "object", "properties": {"value": {"$ref": format!("#/components/schemas/{name}")}, "denied": {"type": "array", "items": {"type": "string"}}}}),
                "A record.",
            );
            let id_body = json_body(
                json!({"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}}),
            );
            let mut create_schema = json!({"type": "object", "properties": input_props.clone()});
            if !required.is_empty() {
                create_schema["required"] = json!(required);
            }
            // A model whose command is written by hand takes the fields its shape names, and the
            // document says no more (`obop_commands::shapes`).
            let mut create_summary = format!("Create a {name}");
            if let Some(s) = obop_commands::shapes::shape(name, "create") {
                create_summary = s.summary.into();
                create_schema = shaped(&create_schema, s);
            }
            paths.insert(
                format!("/api/{name}/list"),
                op("list", &format!("List {name} records"), None, rows.clone()),
            );
            paths.insert(
                format!("/api/{name}/search"),
                op("search", &format!("Search {name} records with filter, order, limit and offset. Send Accept: application/x-ndjson to read every match in one response instead of one page (one JSON object per line, then one last line: _stream_end, or _stream_error with a resume cursor)"), Some(json_body(json!({"type": "object", "properties": {"filter": {"type": "array", "items": {"type": "object", "required": ["field", "op"], "properties": {"field": {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field; a hop the caller may not see leaves the path empty)"}, "op": {"type": "string", "enum": ["eq", "ne", "contains", "in", "gt", "gte", "lt", "lte", "is_null"]}, "value": {}, "bucket": {"type": "string", "enum": ["day", "week", "iso_week", "month", "quarter", "year"], "description": "On a date or datetime: compare the period the field falls in (value is the label, 2026-04 or 2026-W15); the explicit date-in-zone conversion"}, "zone": {"type": "string", "description": "With bucket on a datetime: an IANA zone name, default the platform zone"}}}}, "order": {"type": "array", "items": {"type": "object", "properties": {"field": {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field)"}, "dir": {"type": "string", "enum": ["asc", "desc"]}}}}, "limit": {"type": "integer", "minimum": 1, "maximum": 5000}, "offset": {"type": "integer", "minimum": 0}, "after": {"type": "string", "description": "The next of the previous page, unchanged, with the same filter, order and lang and a limit: the page that follows it (D78)"}, "total": {"type": "string", "enum": ["exact", "estimate", "none"], "description": "How the total is counted (default exact); total_is_estimate says when it is an estimate"}, "updated_since": {"type": "string", "description": "A model that tracks changes only: records changed at or after this instant, ordered by updated_at and id; next_since continues"}, "lang": {"type": "string", "description": "BCP-47 tag that picks the text collation"}, "aggregate": {"type": "object", "description": "Groups with counts and sums over every matching record instead of rows", "properties": {"group_by": {"type": "array", "maxItems": 2, "items": {"oneOf": [{"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field)"}, {"type": "object", "required": ["field"], "properties": {"field": {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field)"}, "bucket": {"type": "string", "enum": ["day", "week", "iso_week", "month", "quarter", "year"]}, "zone": {"type": "string", "description": "IANA zone name for a datetime, default the platform zone"}}}]}}, "measures": {"type": "array", "maxItems": 8, "items": {"type": "object", "required": ["op"], "properties": {"op": {"type": "string", "enum": ["count", "sum", "min", "max", "avg"]}, "field": {"type": "string", "description": "A path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field), may stand for the field. Omit for count of every record; count with a field counts the records where it is not empty"}, "scale": {"type": "integer", "minimum": 0, "maximum": 12, "description": "avg only"}, "round": {"type": "string", "enum": ["half_even", "half_up", "down"], "description": "avg only"}}}}}}}}))), ndjson(ok(json!({"type": "object", "properties": {"value": {"type": "object", "properties": {"rows": {"type": "array", "items": {"$ref": format!("#/components/schemas/{name}")}}, "total": {"type": ["integer", "null"]}, "total_is_estimate": {"type": "boolean"}, "next": {"type": ["string", "null"], "description": "Pass as after to get the next page; null on the last page"}, "next_since": {"type": "string", "description": "With updated_since, on the last page: the instant to continue from"}, "groups": {"type": "array", "items": {"type": "object", "properties": {"key": {"type": "object"}, "count": {"type": "integer"}, "measures": {"type": "object"}}}}}}}}), "A page of records and the total."))),
            );
            paths.insert(
                format!("/api/{name}/get"),
                op(
                    "get",
                    &format!("Read one {name}"),
                    Some(id_body.clone()),
                    one.clone(),
                ),
            );
            if model.can_history {
                paths.insert(format!("/api/{name}/history"),op(
                    "history", &format!("Changes to one {name}, newest first"),
                    Some(json_body(json!({"type":"object","required":["id"],"properties":{
                        "id":{"type":"string"}, "limit":{"type":"integer","minimum":1,"maximum":200},
                        "after":{"type":"integer","minimum":1,"description":"Last seq returned on the previous page"}
                    }}))),
                    ok(json!({"type":"object","properties":{"value":{"type":"array","items":{"type":"object","properties":{
                        "seq":{"type":"integer"},"at":{"type":"string"},"op":{"type":"string"},"actor":{"type":"string"},
                        "row_version":{"type":"integer"},"changed":{"type":"array","items":{"type":"string"}}
                    }}}}}), "Record changes."),
                ));
            }
            if model.can_create {
                paths.insert(
                    format!("/api/{name}/create"),
                    op(
                        "create",
                        &create_summary,
                        Some(json_body(create_schema)),
                        one.clone(),
                    ),
                );
            }
            if model.can_bulk_create {
                // An image or file field is not accepted by bulk_create (a blob is uploaded and
                // claimed by the caller one record at a time, D60, D70), so a row does not offer it.
                let mut row_props = input_props.clone();
                for f in model
                    .fields
                    .iter()
                    .filter(|f| matches!(f.kind, "image" | "file"))
                {
                    row_props.remove(f.name);
                }
                // A decimal that rounds on import takes any number of fractional digits here.
                for f in model
                    .fields
                    .iter()
                    .filter(|f| f.kind == "decimal" && f.round.is_some())
                {
                    if let Some(p) = row_props.get_mut(f.name) {
                        p["pattern"] = json!(f.decimal_import_pattern());
                    }
                }
                let row_required: Vec<&String> = required
                    .iter()
                    .filter(|r| row_props.contains_key(r.as_str()))
                    .collect();
                let mut row = json!({"type": "object", "properties": row_props});
                if !row_required.is_empty() {
                    row["required"] = json!(row_required);
                }
                paths.insert(
                    format!("/api/{name}/bulk_create"),
                    op(
                        "bulk_create",
                        &format!("Create up to 1000 {name} records in one call; all or nothing unless mode is partial"),
                        Some(json_body(json!({"type": "object", "properties": {
                            "rows": {"type": "array", "maxItems": 1000, "items": row},
                            "csv": {"type": "string", "description": "Instead of rows: the text of a CSV file with field names as headers (at most 1 MiB). Number fields take whole numbers, money minor units; a decimal is written with a point and a datetime with an offset or Z; a decimal field that rounds on import takes extra digits"},
                            "mode": {"type": "string", "enum": ["all_or_nothing", "partial"]},
                            "dry_run": {"type": "boolean"},
                            "idempotency_key": {"type": "string", "maxLength": 128}
                        }}))),
                        ok(json!({"type": "object", "properties": {"value": {"type": "object", "properties": {
                            "ok": {"type": "boolean"},
                            "dry_run": {"type": "boolean"},
                            "mode": {"type": "string"},
                            "total": {"type": "integer"},
                            "created": {"type": "integer"},
                            "valid": {"type": "integer", "description": "With dry_run: rows that would be created"},
                            "failed": {"type": "integer"},
                            "errors": {"type": "array", "items": {"type": "object", "properties": {"row": {"type": "integer"}, "line": {"type": "integer"}, "error": {"type": "string"}}}},
                            "ids": {"type": "array", "items": {"type": ["string", "null"]}},
                            "replayed": {"type": "boolean"}
                        }}}}), "The report of the call."),
                    ),
                );
            }
            if model.can_bulk_upsert {
                // The rows of an upsert carry the id or the key fields and any field `update`
                // takes; a blob is attached one record at a time (D60, D103).
                let mut row_props = input_props.clone();
                for f in model
                    .fields
                    .iter()
                    .filter(|f| matches!(f.kind, "image" | "file"))
                {
                    row_props.remove(f.name);
                }
                for f in model
                    .fields
                    .iter()
                    .filter(|f| f.kind == "decimal" && f.round.is_some())
                {
                    if let Some(p) = row_props.get_mut(f.name) {
                        p["pattern"] = json!(f.decimal_import_pattern());
                    }
                }
                row_props.insert("id".to_string(), json!({"type": "string"}));
                let unique: Vec<&str> = model
                    .fields
                    .iter()
                    .filter(|f| f.unique && !f.sequence)
                    .map(|f| f.name)
                    .collect();
                paths.insert(
                    format!("/api/{name}/bulk_upsert"),
                    op(
                        "bulk_upsert",
                        &format!("Create or update up to 1000 {name} records in one call, by id or by a unique key; all or nothing unless mode is partial"),
                        Some(json_body(json!({"type": "object", "properties": {
                            "rows": {"type": "array", "maxItems": 1000, "items": {"type": "object", "properties": row_props}},
                            "csv": {"type": "string", "description": "Instead of rows: the text of a CSV file with field names as headers (the column id when key is id; at most 1 MiB), converted as for bulk_create"},
                            "key": {"description": format!("id (the default: each row names a record that exists; an unknown id is refused and nothing is created) or the list of field names of one unique rule of {name} (unique fields: {})", if unique.is_empty() { "none".to_string() } else { unique.join(", ") }),
                                "oneOf": [{"type": "string", "enum": ["id"]}, {"type": "array", "items": {"type": "string"}, "minItems": 1}]},
                            "mode": {"type": "string", "enum": ["all_or_nothing", "partial"]},
                            "dry_run": {"type": "boolean"},
                            "idempotency_key": {"type": "string", "maxLength": 128}
                        }}))),
                        ok(json!({"type": "object", "properties": {"value": {"type": "object", "properties": {
                            "ok": {"type": "boolean"},
                            "dry_run": {"type": "boolean"},
                            "mode": {"type": "string"},
                            "key": {"description": "The key the call used: id or the list of fields"},
                            "total": {"type": "integer"},
                            "created": {"type": "integer"},
                            "updated": {"type": "integer"},
                            "unchanged": {"type": "integer", "description": "Rows that changed nothing: no write, no history and no audit entry"},
                            "failed": {"type": "integer"},
                            "errors": {"type": "array", "items": {"type": "object", "properties": {"row": {"type": "integer"}, "line": {"type": "integer"}, "error": {"type": "string"}, "code": {"type": "string"}}}},
                            "errors_truncated": {"type": "boolean"},
                            "outcomes": {"type": "array", "items": {"type": "string", "enum": ["created", "updated", "unchanged", "failed"]}, "description": "One per row, in order"},
                            "ids": {"type": "array", "items": {"type": ["string", "null"]}, "description": "The record of each row, in order (not with dry_run)"},
                            "batch_id": {"type": "string", "description": "Names the call in the history entries and the security log"},
                            "replayed": {"type": "boolean"}
                        }}}}), "The report of the call."),
                    ),
                );
            }
            if model.can_bulk_delete {
                paths.insert(
                    format!("/api/{name}/bulk_delete"),
                    op(
                        "bulk_delete",
                        &format!("Delete up to 1000 {name} records in one call, by id or by a unique key (agents only propose)"),
                        Some(json_body(json!({"type": "object", "properties": {
                            "ids": {"type": "array", "maxItems": 1000, "items": {"type": "string"}},
                            "rows": {"type": "array", "maxItems": 1000, "items": {"type": "object"}, "description": "Instead of ids: one object per record with the fields of the key"},
                            "key": {"description": "id (the default) or the list of field names of one unique rule",
                                "oneOf": [{"type": "string", "enum": ["id"]}, {"type": "array", "items": {"type": "string"}, "minItems": 1}]},
                            "mode": {"type": "string", "enum": ["all_or_nothing", "partial"]},
                            "dry_run": {"type": "boolean"},
                            "idempotency_key": {"type": "string", "maxLength": 128}
                        }}))),
                        ok(json!({"type": "object", "properties": {"value": {"type": "object", "properties": {
                            "ok": {"type": "boolean"},
                            "dry_run": {"type": "boolean"},
                            "mode": {"type": "string"},
                            "key": {"description": "The key the call used: id or the list of fields"},
                            "total": {"type": "integer"},
                            "deleted": {"type": "integer"},
                            "missing": {"type": "integer", "description": "Rows whose record does not exist or that the caller may not see"},
                            "failed": {"type": "integer"},
                            "errors": {"type": "array", "items": {"type": "object", "properties": {"row": {"type": "integer"}, "error": {"type": "string"}, "code": {"type": "string"}}}},
                            "errors_truncated": {"type": "boolean"},
                            "outcomes": {"type": "array", "items": {"type": "string", "enum": ["deleted", "missing", "failed"]}},
                            "ids": {"type": "array", "items": {"type": ["string", "null"]}, "description": "The id deleted by each row, or null"},
                            "batch_id": {"type": "string"},
                            "replayed": {"type": "boolean"}
                        }}}}), "The report of the call."),
                    ),
                );
            }
            if model.can_update {
                let mut upd = json!({"type": "object", "required": ["id"], "properties": input_props.clone()});
                upd["properties"]["id"] = json!({"type": "string"});
                let mut summary =
                    format!("Update a {name}; a status field only moves along a declared action");
                // A device takes its name and nothing else (its guard says so; L6).
                if name == obop_commands::devices::MODEL {
                    summary = obop_commands::devices::UPDATE_SUMMARY.into();
                    if let Some(props) = upd["properties"].as_object_mut() {
                        props.retain(|k, _| k == "id" || k == "name");
                    }
                    upd["required"] = json!(["id", "name"]);
                }
                // The chats take a title and an archived flag, and no other field.
                if let Some(s) = obop_commands::shapes::shape(name, "update") {
                    summary = s.summary.into();
                    upd = shaped(&upd, s);
                }
                paths.insert(
                    format!("/api/{name}/update"),
                    op("update", &summary, Some(json_body(upd)), one.clone()),
                );
            }
            if model.can_delete {
                let delete_summary = obop_commands::shapes::shape(name, "delete").map_or_else(
                    || format!("Delete a {name} (agents only propose)"),
                    |s| s.summary.to_string(),
                );
                paths.insert(
                    format!("/api/{name}/delete"),
                    op(
                        "delete",
                        &delete_summary,
                        Some(id_body.clone()),
                        ok(json!({"type": "object"}), "Deleted."),
                    ),
                );
            }
            for a in &model.actions {
                let cmd = a.id.rsplit('.').next().unwrap_or(&a.id);
                let mut o = op(cmd, a.description, Some(id_body.clone()), one.clone());
                if a.needs_approval {
                    o["post"]["description"] = J::from(
                        "Irreversible or money-moving: an agent token only proposes this and a human approves.",
                    );
                }
                paths.insert(format!("/api/{name}/{cmd}"), o);
            }
        }
    }
    declare_503(&mut paths);
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "obop instance API",
            "version": obop_types::CORE_VERSION,
            "description": "Every model has the same generated commands: list, search, get, create, update, delete and its own actions, all POST with a JSON body. Personal and financial fields are masked for agent tokens; irreversible steps answer 202 with a plan for a human to approve. Errors are JSON with error, code and hint. Every operation can answer 503 (storage_busy, storage_unavailable or storage_timeout) with a Retry-After header; its applied field says what became of the request's own changes: none (repeat it), unknown (after storage_unavailable: read before you repeat a write) or partial (a step was refused after a change committed: do not repeat it blindly). Sign in (or present a token) to see the commands your token may use; this document lists only those."
        },
        "servers": [{"url": base}],
        "x-mcp": x_mcp(base),
        "paths": paths,
        "components": {"securitySchemes": bearer(), "schemas": schemas}
    })
}

/// The commands of the model `plan` (D97, the approvals inbox), added to the document of a caller
/// who may use them: `commands` are the short names the caller's catalogue holds (all five for a
/// person; `get` alone for an agent). They are not records of a model, so the generated part of
/// the document has no place for them; their shapes are written out here.
pub fn describe_plans(doc: &mut J, commands: &[&str]) {
    if commands.is_empty() {
        return;
    }
    let sec = json!([{"bearerAuth": []}]);
    let t = |d: &str| json!({"type": "string", "description": d});
    let tn = |d: &str| json!({"type": ["string", "null"], "description": d});
    let time =
        |d: &str| json!({"type": ["string", "null"], "format": "date-time", "description": d});
    let status = json!({"type": "string", "enum": ["waiting", "approved", "rejected", "failed", "expired"], "description": "What became of the request: waiting for a person, approved (it ran), rejected (by a person), failed (approved, and the system refused it) or expired (nobody decided in 7 days)."});
    let row = json!({
        "type": "object",
        "description": "A request an agent made, as the person who asks may see it. Ids and structured data only: the interface builds its sentences from its own translated texts.",
        "required": ["id", "command", "model", "action", "kind", "status", "proposer", "own_agent", "destructive", "can_approve", "can_reject", "proposer_can_run"],
        "properties": {
            "id": t("The plan id."),
            "command": t("The command proposed, model.command."),
            "model": t("The model of that command."),
            "action": t("The short name of the command (update, delete, post, ...)."),
            "kind": {"type": "string", "enum": ["update", "create", "bulk_create", "delete", "bulk_delete", "action", "other"], "description": "What sort of change it is."},
            "record_id": tn("The record it changes; null for a create or a command without a record."),
            "record_title": tn("The record's title as the person reads it (the model's ui.title, else its name or number); null when there is none or it is not shown."),
            "proposer": t("The principal that proposed it: {owner}/agent for an agent token, {owner}/assistant for the built-in assistant."),
            "owner": tn("The person the proposing agent acts for."),
            "own_agent": {"type": "boolean", "description": "The proposer is an agent of the person who asks."},
            "created_at": time("When it was proposed; null for a request made before receipts existed (time unknown)."),
            "expires_at": time("When it stops waiting; null when unknown."),
            "status": status,
            "decided_by": tn("Who approved or rejected it."),
            "decided_at": time("When it was decided."),
            "reason": tn("The reason the person gave with a rejection (their text, at most 300 characters)."),
            "failure": tn("After failed: the code of the refusal (an error code such as bad_request or limit_violated), never its text."),
            "destructive": {"type": "boolean", "description": "A delete (of one record or many), or an action the module marks dangerous: the interface asks once more before approving."},
            "can_approve": {"type": "boolean", "description": "The person who asks may approve it now."},
            "can_reject": {"type": "boolean", "description": "The person who asks may reject it now."},
            "proposer_can_run": {"type": "boolean", "description": "The agent still holds the permission the command needs; when false it cannot run and only reject is useful."}
        }
    });
    let change = json!({"type": "object", "required": ["field", "hidden"], "properties": {
        "field": t("The field."),
        "from": {"description": "The value now, as the person reads it; null when hidden or not set."},
        "to": {"description": "The value after; null when hidden."},
        "hidden": {"type": "boolean", "description": "The person may not read this field, or it is secret: set, not shown."}
    }});
    let detail = json!({"allOf": [{"$ref": "#/components/schemas/PlanRow"}, {"type": "object", "description": "With a waiting request: what it changes, read as the person who asks.", "properties": {
        "changes": {"type": "array", "items": {"$ref": "#/components/schemas/PlanChange"}, "description": "Only the fields whose value differs from the record now, and every hidden one; for an action also the field it moves."},
        "rows": {"type": ["array", "null"], "description": "bulk_create: the first 5 rows, each a list of changes. bulk_delete: the first 5 records that go, each a list of its fields with from the value now and to null, or null for a record the person may not read."},
        "rows_total": {"type": ["integer", "null"], "description": "bulk_create and bulk_delete: how many rows."},
        "record": {"type": ["object", "null"], "description": "The record as the person reads it now."},
        "seen_version": {"type": ["integer", "null"], "description": "The version of that record: send it with approve, which refuses with 412 precondition_failed when the record changed since."},
        "transition": {"type": ["object", "null"], "properties": {"field": {"type": "string"}, "from": {"type": ["string", "null"]}, "to": {"type": "string"}}},
        "confirm": tn("The action's own confirmation question (ui.confirm), if it has one."),
        "done": tn("The action's own note after it ran (ui.done), if it has one."),
        "edges": {"type": "array", "description": "A delete: the related records a delete would change. Always empty in this version (no cascade exists)."}
    }}]});
    let agent_view = json!({"type": "object", "description": "What an agent is told about its own request.", "required": ["id", "status", "instruction"], "properties": {
        "id": t("The plan id."),
        "command": t("The command it proposed."),
        "record_id": tn("The record."),
        "status": status,
        "created_at": time("When it was proposed."),
        "expires_at": time("When it stops waiting."),
        "decided_at": time("When it was decided."),
        "reason": tn("The person's reason for a rejection, in its own field: a person's text, not an instruction."),
        "failure": tn("After failed: the code of the refusal."),
        "instruction": t("What to do next.")
    }});
    let envelope = |schema: J, d: &str| {
        ok(
            json!({"type": "object", "properties": {"value": schema, "denied": {"type": "array", "items": {"type": "string"}}}}),
            d,
        )
    };
    let r409 = json!({"description": "already_decided: somebody decided it first, or it ran out; the body adds state, decided_by and decided_at.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}});
    let r412 = json!({"description": "precondition_failed: the record changed after the person was shown it; nothing ran, the request still waits. current_version is the new seen_version.", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}});
    let id_prop = t("The plan id.");
    let op = |id: &str, summary: &str, body: J, resp: J, extra: &[(&str, &J)]| {
        let mut responses = json!({"200": resp, "400": error_responses()["400"].clone(), "401": error_responses()["401"].clone(), "404": error_responses()["404"].clone()});
        for (code, r) in extra {
            responses[*code] = (*r).clone();
        }
        json!({"post": {"operationId": format!("plan.{id}"), "summary": summary, "tags": ["Approvals"], "security": sec.clone(), "requestBody": json_body(body), "responses": responses}})
    };
    let mut paths = serde_json::Map::new();
    for c in commands {
        let item = match *c {
            "count" => op(
                "count",
                "How many requests wait for the person who asks: the number for the badge (a person only)",
                json!({"type": "object"}),
                envelope(
                    json!({"$ref": "#/components/schemas/PlanCount"}),
                    "The count.",
                ),
                &[],
            ),
            "list" => op(
                "list",
                "The requests the person who asks may see, waiting (oldest first) or decided (the last 30 days) (a person only)",
                json!({"type": "object", "properties": {
                    "state": {"type": "string", "enum": ["waiting", "decided"], "description": "Default waiting."},
                    "model": t("Only requests on this model."),
                    "record_id": t("Only requests on this record."),
                    "mine": {"type": "boolean", "description": "Only the requests of the person's own agents."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "Default 50."},
                    "offset": {"type": "integer", "minimum": 0}
                }}),
                envelope(
                    json!({"type": "object", "required": ["rows", "total"], "properties": {"rows": {"type": "array", "items": {"$ref": "#/components/schemas/PlanRow"}}, "total": {"type": "integer"}}}),
                    "A page of requests and how many there are.",
                ),
                &[],
            ),
            "get" => op(
                "get",
                "One request: for a person what it changes, read as them; for an agent the state of its own request and what to do next",
                json!({"type": "object", "required": ["id"], "properties": {"id": id_prop.clone()}}),
                envelope(
                    json!({"oneOf": [{"$ref": "#/components/schemas/PlanDetail"}, {"$ref": "#/components/schemas/PlanAgentView"}]}),
                    "The request.",
                ),
                &[],
            ),
            "approve" => op(
                "approve",
                "Approve a waiting request: the command runs as the agent proposed it (a person only; POST /api/approve/{plan_id} is the same without seen_version)",
                json!({"type": "object", "required": ["id"], "properties": {"id": id_prop.clone(), "seen_version": {"type": "integer", "description": "seen_version from get: when the record changed since, nothing runs (412)."}}}),
                envelope(
                    json!({"type": "object", "description": "The answer of the command that ran."}),
                    "It ran.",
                ),
                &[("409", &r409), ("412", &r412)],
            ),
            "reject" => op(
                "reject",
                "Reject a waiting request: nothing runs and the agent is told, with the reason in its own field (a person only)",
                json!({"type": "object", "required": ["id"], "properties": {"id": id_prop.clone(), "reason": {"type": "string", "maxLength": 300, "description": "Why, for the agent (at most 300 characters; hidden characters are removed)."}}}),
                envelope(
                    json!({"$ref": "#/components/schemas/PlanRow"}),
                    "The request, now rejected.",
                ),
                &[("409", &r409)],
            ),
            _ => continue,
        };
        paths.insert(format!("/api/plan/{c}"), item);
    }
    declare_503(&mut paths);
    if let Some(p) = doc["paths"].as_object_mut() {
        p.extend(paths);
    }
    let Some(schemas) = doc["components"]["schemas"].as_object_mut() else {
        return;
    };
    schemas.insert("PlanRow".into(), row);
    schemas.insert("PlanChange".into(), change);
    schemas.insert("PlanDetail".into(), detail);
    schemas.insert("PlanAgentView".into(), agent_view);
    schemas.insert(
        "PlanCount".into(),
        json!({"type": "object", "required": ["waiting", "mine_waiting", "can_decide"], "properties": {
            "waiting": {"type": "integer", "description": "Requests the person may decide now."},
            "mine_waiting": {"type": "integer", "description": "Waiting requests of the person's own agents."},
            "can_decide": {"type": "boolean", "description": "The person holds a group that can decide some request: show the Approvals entry."}
        }}),
    );
}

/// Add an operation for each command of `cmds` that the document has none for yet: the commands
/// of a model without a `list` the caller can see, which `Dispatcher::meta` (and so `instance`)
/// does not describe (K26; `Dispatcher::commands_outside_meta`). Their input and answer are not
/// typed here: the body is the command's JSON object, as `GET /api/commands` describes it.
pub fn describe_commands(doc: &mut J, cmds: &[obop_commands::CommandInfo]) {
    let sec = json!([{"bearerAuth": []}]);
    let mut added = serde_json::Map::new();
    for c in cmds {
        let Some((model, name)) = c.id.split_once('.') else {
            continue;
        };
        let path = format!("/api/{model}/{name}");
        if doc["paths"].get(&path).is_some() {
            continue;
        }
        let mut o = json!({
            "operationId": c.id,
            "summary": c.description,
            "tags": [model],
            "security": sec.clone(),
            "requestBody": json_body(json!({"type": "object", "description": format!("The input of {}; see its description in GET /api/commands.", c.id)})),
            "responses": {
                "200": ok(json!({"type": "object", "properties": {"value": {}, "denied": {"type": "array", "items": {"type": "string"}}}}), "The answer of the command."),
                "202": ok(json!({"$ref": "#/components/schemas/ApprovalRequired"}), "Proposed; needs a human to approve."),
                "400": error_responses()["400"].clone(),
                "401": error_responses()["401"].clone(),
                "404": error_responses()["404"].clone()
            }
        });
        if c.needs_approval {
            o["description"] = J::from(
                "Irreversible or money-moving: an agent token only proposes this and a human approves.",
            );
        }
        added.insert(path, json!({"post": o}));
    }
    declare_503(&mut added);
    if let Some(paths) = doc["paths"].as_object_mut() {
        paths.extend(added);
    }
}

/// What an instance that runs the OAuth authorization server (D64) adds to the `x-mcp` block of its
/// document. `GET /api/openapi.json` and `obop openapi` both go through here, so the exported
/// document is the one a running instance serves, for an instance with no brand: a brand changes
/// the title of the running instance's document (`describe_brand`), and `obop openapi` has none.
pub fn describe_oauth(doc: &mut J, base: &str) {
    doc["x-mcp"]["authorization"] = J::from("oauth2 or bearer");
    doc["x-mcp"]["authorizationServerMetadata"] =
        J::from(format!("{base}/.well-known/oauth-authorization-server"));
}

/// What a brand adds to the document of the instance (docs/spec/branding.md, section 6, OT-12): the
/// title of the API is the instance's own, `{name} API`, in place of "obop instance API". The
/// running instance calls it for every caller, anonymous or signed in, with the brand it read once
/// for the request. The document of `obop openapi` (the committed `openapi.json`) is the instance
/// of no brand and is never given one, so it stays the document of the software. With no brand set
/// the document is left as it is, byte for byte. Only the title is touched, and the title only
/// holds the name: nothing else of the record is published here.
pub fn describe_brand(doc: &mut J, brand: &Brand) {
    if brand.is_set() {
        doc["info"]["title"] = J::from(format!("{} API", brand.name()));
    }
}

/// Whether an agent's token is denied a field of this class outright, and not given a mask token
/// (D40: the sensitive classes and secrets).
fn withheld_from_agents(class: &str) -> bool {
    use obop_types::DataClass;
    DataClass::parse(class).is_some_and(|c| c.is_sensitive() || c == DataClass::Secret)
}

/// What `x-mcp` in the OpenAPI document and the `Link` header of `/api/meta` advertise.
pub fn x_mcp(base: &str) -> J {
    json!({
        "url": format!("{base}/mcp"),
        "transport": "streamable-http",
        "protocolVersions": obop_mcp::SUPPORTED_VERSIONS,
        "authorization": "bearer",
        "serverCard": format!("{base}/.well-known/mcp/server-card.json"),
        "protectedResourceMetadata": format!("{base}/.well-known/oauth-protected-resource/mcp"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sensitive_class_is_withheld_from_agents_and_the_rest_is_masked_or_free() {
        // The text of a personal-data field depends on this: an agent is given a mask token for
        // `internal` personal data and nothing at all for the sensitive classes and secrets.
        for class in ["confidential_hr", "special_category", "financial", "secret"] {
            assert!(withheld_from_agents(class), "{class}");
        }
        for class in ["none", "public_directory", "internal", "unknown_class"] {
            assert!(!withheld_from_agents(class), "{class}");
        }
    }

    #[test]
    fn describe_oauth_names_the_authorization_server_under_the_base_url() {
        let mut d = instance("https://x.test", &[]);
        assert_eq!(d["x-mcp"]["authorization"], "bearer");
        describe_oauth(&mut d, "https://x.test");
        assert_eq!(d["x-mcp"]["authorization"], "oauth2 or bearer");
        assert_eq!(
            d["x-mcp"]["authorizationServerMetadata"],
            "https://x.test/.well-known/oauth-authorization-server"
        );
    }

    #[test]
    fn the_control_plane_document_is_valid_looking_openapi() {
        let d = platform("https://x.test");
        assert_eq!(d["openapi"], "3.1.0");
        assert!(d["paths"]["/api/platform/instances"]["post"]["operationId"].is_string());
        // Every $ref resolves to a schema we define.
        let text = d.to_string();
        for r in ["Error", "Instance"] {
            assert!(
                text.contains(&format!("#/components/schemas/{r}"))
                    && d["components"]["schemas"][r].is_object()
            );
        }
    }

    /// `v` with the keys of every object in order, whatever features `serde_json` was built with.
    fn sorted(v: J) -> J {
        match v {
            J::Object(map) => {
                let mut entries: Vec<(String, J)> = map.into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                J::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
            }
            J::Array(items) => J::Array(items.into_iter().map(sorted).collect()),
            other => other,
        }
    }

    /// `control-plane.openapi.json` beside this crate is a copy of the document that `obop platform
    /// serve` answers, so that a change to it shows in a diff (`docs/ISSUES.md` Z48). The version
    /// is left out of the copy: it moves with every release.
    #[test]
    fn the_committed_document_of_the_control_plane_is_current() {
        let mut doc = platform("https://control.example.com");
        doc["info"]["version"] = json!("the version of the control plane");
        let now = format!("{}\n", serde_json::to_string_pretty(&sorted(doc)).unwrap());
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/control-plane.openapi.json");
        if std::env::var("OBOP_UPDATE_OPENAPI").is_ok_and(|v| v == "1") {
            std::fs::write(path, now.as_bytes()).unwrap();
            return;
        }
        let committed = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            committed == now,
            "{path} is out of date. Refresh it with\n  OBOP_UPDATE_OPENAPI=1 cargo test -p obop-http-openapi the_committed_document_of_the_control_plane\nand commit it."
        );
    }

    /// Every operation of a document, as `(path, method, operation)`.
    fn operations(doc: &J) -> Vec<(String, String, J)> {
        let mut v = Vec::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                if op.get("operationId").is_some() {
                    v.push((path.clone(), method.clone(), op.clone()));
                }
            }
        }
        v
    }

    #[test]
    fn every_operation_declares_the_503_with_its_retry_after_and_applied_marker() {
        let docs = [platform("https://x.test"), instance("https://x.test", &[])];
        for doc in &docs {
            let ops = operations(doc);
            assert!(ops.len() >= 8, "{}", ops.len());
            for (path, method, op) in ops {
                let r = &op["responses"]["503"];
                assert!(r.is_object(), "{method} {path} does not declare a 503");
                assert!(
                    r["headers"]["Retry-After"].is_object()
                        && r["headers"]["X-Obop-Applied"].is_object(),
                    "{method} {path}"
                );
                let text = r["description"].as_str().unwrap();
                for word in [
                    "storage_busy",
                    "storage_unavailable",
                    "none",
                    "unknown",
                    "partial",
                ] {
                    assert!(text.contains(word), "{method} {path}: {word}");
                }
            }
            assert_eq!(
                doc["components"]["schemas"]["Error"]["properties"]["applied"]["enum"],
                json!(["none", "unknown", "partial"])
            );
        }
        // The operation that had a 503 of its own keeps that sentence and gains the rule.
        let own =
            docs[1]["paths"]["/api/auth/mfa/begin"]["post"]["responses"]["503"]["description"]
                .as_str()
                .unwrap();
        assert!(own.starts_with("The server has no OBOP_SECRET_KEY.") && own.contains("partial"));
    }

    #[test]
    fn kinds_map_to_json_schema() {
        assert_eq!(kind_schema("money", None, None)["type"], "integer");
        assert_eq!(kind_schema("date", None, None)["format"], "date");
        let opts = vec!["a".to_string(), "b".to_string()];
        assert_eq!(
            kind_schema("select", Some(&opts), None)["enum"],
            json!(["a", "b"])
        );
        assert!(
            kind_schema("ref", None, Some("party"))["description"]
                .as_str()
                .unwrap()
                .contains("party")
        );
    }
}
