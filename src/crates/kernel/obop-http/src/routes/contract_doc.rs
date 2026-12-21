//! The contract documents (D102 R5, Decision 17): `/api/openapi-<contract>.json`, an OpenAPI 3.1
//! description of the routes of one contract, generated from the same data the router is built
//! from (`RouteTree`, `Route`, `Bind`, `Render`), so it cannot drift from the routes.
//!
//! **Who reads it.** A principal that holds the group of a route of the contract sees that route
//! (and every open route of the contract, which has no group and is public); one that holds the
//! group of none of the contract's keyed routes gets 404, the same answer as for a contract that
//! does not exist. A person, an agent or a service key of that contract may ask; a request with no
//! key gets 401 whether or not the contract exists. A key of another contract, and a key with no
//! contract (a core key), get 403 `service_account`, as at every other door they are not for.
//!
//! **What it says, and does not.** Paths, methods, the parameters and body fields the routes read
//! (with `Int` and `Bool` where a bind converts), the success status and the names of the fields of
//! an answer, the key reader's places, the cache and the refusals every route can give. Field types
//! of an answer and of a body are left open (`{}`) because the route binds a name to a command
//! field and the type is the command's; the document makes no claim it cannot check. It never
//! names a command, a model, an upstream service or a group.

use super::*;
use serde_json::Map;

const NOT_CHECKED: &str = "the type is the command's and is not stated here";

/// A route of the contract with the prefix of its tree.
pub(super) struct Entry<'a> {
    pub tree: &'a RouteTree,
    pub route: &'a Route,
}

/// The routes of `contract` in the mounted trees, in the order they were declared.
pub(super) fn entries<'a>(
    trees: impl IntoIterator<Item = &'a RouteTree>,
    contract: &str,
) -> Vec<Entry<'a>> {
    trees
        .into_iter()
        .flat_map(|t| {
            t.routes
                .iter()
                .filter(|r| r.contract == contract)
                .map(move |route| Entry { tree: t, route })
        })
        .collect()
}

/// The document of `contract` with every route of it, for a build's trees, with no server and no
/// caller: what `obop routes openapi` prints. `None` when no route has this contract.
pub fn document_of_build(trees: &[RouteTree], contract: &str, base: &str) -> Option<J> {
    document(&entries(trees, contract), contract, base, |_| true)
}

/// The key places of a reader as OpenAPI security schemes: `(name, scheme)`.
fn schemes_of(reader: &KeyReader) -> Vec<(String, J)> {
    let mut out = Vec::new();
    for h in &reader.headers {
        if h == "authorization" && reader.label.contains("authorization (bearer)") {
            out.push((
                "bearer".to_string(),
                json!({"type": "http", "scheme": "bearer",
                       "description": "The service key of the contract."}),
            ));
        } else {
            out.push((
                format!("header-{h}"),
                json!({"type": "apiKey", "in": "header", "name": h,
                       "description": "The service key of the contract."}),
            ));
        }
    }
    for p in &reader.url_params {
        out.push((
            format!("query-{p}"),
            json!({"type": "apiKey", "in": "query", "name": p,
                   "description": "The service key of the contract. A key in a URL reaches the logs of every proxy on the way."}),
        ));
    }
    if out.is_empty() {
        // A reader of the build's own: where the key goes is its business and not stated.
        out.push((
            "key".to_string(),
            json!({"type": "apiKey", "in": "header", "name": "Authorization",
                   "description": format!("The service key of the contract, read as: {}.", reader.label)}),
        ));
    }
    out
}

fn schema_of(kind: Kind) -> J {
    match kind {
        Kind::Text => json!({"type": "string"}),
        Kind::Int => json!({"type": "integer"}),
        Kind::Bool => json!({"type": "boolean"}),
    }
}

fn param_names(path: &str) -> Vec<&str> {
    path.split('/')
        .filter_map(|seg| seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
        .collect()
}

fn object_of(names: &[&str]) -> J {
    let mut props = Map::new();
    for n in names {
        props.insert((*n).to_string(), json!({"description": NOT_CHECKED}));
    }
    json!({"type": "object", "properties": props})
}

fn out_names(fields: &[Out]) -> Vec<&str> {
    fields.iter().map(|o| o.name.as_str()).collect()
}

/// What the success answer of a route holds.
fn success_content(r: &Route) -> Option<J> {
    if r.blob.is_some() {
        return Some(json!({"*/*": {"schema": {"type": "string", "format": "binary"}}}));
    }
    match &r.render {
        Render::Record(fields) => Some(json!({"application/json": {"schema": {
            "type": "object",
            "properties": object_of(&out_names(fields))["properties"],
            "required": out_names(fields),
        }}})),
        Render::Rows {
            fields,
            wrap,
            total,
            carry,
        } => {
            let mut item = object_of(&out_names(fields));
            item["required"] = json!(out_names(fields));
            let rows = json!({"type": "array", "items": item});
            let schema = match wrap {
                None => rows,
                Some(w) => {
                    let mut props = Map::new();
                    props.insert(w.clone(), rows);
                    let mut required = vec![w.clone()];
                    if let Some(t) = total {
                        props.insert(t.clone(), json!({"type": ["integer", "null"]}));
                        required.push(t.clone());
                    }
                    for c in carry {
                        props.insert(c.name.clone(), json!({"description": NOT_CHECKED}));
                        required.push(c.name.clone());
                    }
                    json!({"type": "object", "properties": props, "required": required})
                }
            };
            Some(json!({"application/json": {"schema": schema}}))
        }
        Render::Raw => Some(json!({"application/json": {"schema": {}}})),
        Render::Document => Some(json!({"*/*": {"schema": {"type": "string"}}})),
        Render::Empty => None,
    }
}

fn error_response(text: &str, shaped: bool) -> J {
    if shaped {
        json!({"description": format!("{text} The refusal has the shape this contract fixes.")})
    } else {
        json!({"description": text, "content": {"application/json": {
            "schema": {"$ref": "#/components/schemas/Error"}}}})
    }
}

fn operation(e: &Entry<'_>, verb: Verb, scheme_ids: &[String]) -> J {
    let r = e.route;
    let mut params: Vec<J> = Vec::new();
    for name in param_names(&r.path) {
        let bound = r
            .bind
            .iter()
            .find(|b| b.from == Source::Path(name.to_string()));
        let mut schema = bound.map_or_else(|| json!({"type": "string"}), |b| schema_of(b.kind));
        if matches!(&r.blob, Some(BlobFrom::Hash(p)) if p == name) {
            schema = json!({"type": "string", "pattern": "^[0-9a-f]{64}$"});
        }
        params.push(json!({"name": name, "in": "path", "required": true, "schema": schema}));
    }
    let mut body_fields: Vec<(&str, &Bind)> = Vec::new();
    for b in &r.bind {
        let (place, name) = match &b.from {
            Source::Query(n) => ("query", n),
            Source::Header(n) => ("header", n),
            Source::Body(n) => {
                body_fields.push((n, b));
                continue;
            }
            Source::Path(_) | Source::Fixed(_) => continue,
        };
        let mut schema = schema_of(b.kind);
        if let Some(d) = &b.default {
            schema["default"] = d.clone();
        }
        params.push(json!({"name": name, "in": place, "required": b.required, "schema": schema}));
    }
    let mut op = json!({
        "operationId": if r.verbs.len() > 1 { format!("{}.{}", r.id, verb.as_str().to_lowercase()) } else { r.id.clone() },
        "tags": [e.tree.prefix],
        "parameters": params,
    });
    if verb.has_body() && !body_fields.is_empty() {
        let mut props = Map::new();
        let mut required = Vec::new();
        for (name, b) in &body_fields {
            let mut s = if b.kind == Kind::Text {
                json!({})
            } else {
                schema_of(b.kind)
            };
            if let Some(d) = &b.default {
                s["default"] = d.clone();
            }
            props.insert((*name).to_string(), s);
            if b.required {
                required.push(*name);
            }
        }
        op["requestBody"] = json!({
            "required": !required.is_empty(),
            "content": {"application/json": {"schema": {
                "type": "object", "properties": props, "required": required}}}
        });
    }

    let open = r.access == Access::Open;
    let shaped = e.tree.errors.is_some();
    let ok = r.ok_status.unwrap_or(if matches!(r.render, Render::Empty) {
        204
    } else {
        200
    });
    let mut ok_resp = json!({"description": "The route's answer."});
    if let Some(c) = success_content(r) {
        ok_resp["content"] = c;
    }
    let mut responses = Map::new();
    responses.insert(ok.to_string(), ok_resp);
    if r.blob.is_some() {
        responses.insert(
            "304".into(),
            json!({"description": "The file is the one the If-None-Match header names."}),
        );
    }
    responses.insert(
        "404".into(),
        error_response(
            "The record or the file is not there, or the account may not see it.",
            shaped,
        ),
    );
    if verb.has_body() {
        responses.insert(
            "400".into(),
            error_response("The body is not what the route reads.", shaped),
        );
        responses.insert(
            "413".into(),
            error_response("The body is larger than the route reads.", shaped),
        );
    } else if !params.is_empty() {
        responses.insert(
            "400".into(),
            error_response("A parameter is not what the route reads.", shaped),
        );
    }
    if !open {
        responses.insert(
            "401".into(),
            error_response("No key, or a key nobody holds.", shaped),
        );
        responses.insert(
            "403".into(),
            error_response(
                "The key is for another contract, or its account lacks the route's group.",
                shaped,
            ),
        );
        op["security"] = J::Array(scheme_ids.iter().map(|id| json!({ id: [] })).collect());
    } else {
        op["security"] = json!([]);
    }
    if !open || r.open_limit_per_day.is_some() {
        responses.insert(
            "429".into(),
            error_response(
                "Too many calls; Retry-After says when to try again.",
                shaped,
            ),
        );
    }
    responses.insert(
        "503".into(),
        error_response("The server is busy; try again.", shaped),
    );
    op["responses"] = J::Object(responses);
    op
}

/// The document of `contract` for the routes `keep` lets through. `None` when none is left.
pub(super) fn document(
    entries: &[Entry<'_>],
    contract: &str,
    base: &str,
    keep: impl Fn(&Route) -> bool,
) -> Option<J> {
    let mut paths: BTreeMap<String, Map<String, J>> = BTreeMap::new();
    let mut schemes: BTreeMap<String, J> = BTreeMap::new();
    for e in entries.iter().filter(|e| keep(e.route)) {
        let reader = e.tree.reader_of(e.route);
        let found = schemes_of(reader);
        let ids: Vec<String> = found.iter().map(|(id, _)| id.clone()).collect();
        for (id, scheme) in found {
            schemes.entry(id).or_insert(scheme);
        }
        let item = paths
            .entry(format!("/api/{}{}", e.tree.prefix, e.route.path))
            .or_default();
        for &verb in &e.route.verbs {
            item.insert(verb.as_str().to_lowercase(), operation(e, verb, &ids));
        }
    }
    if paths.is_empty() {
        return None;
    }
    let major = contract.split_once('@').map_or("1", |(_, m)| m);
    Some(json!({
        "openapi": "3.1.0",
        "info": {
            "title": format!("Contract {contract}"),
            "version": major,
            "description": "The routes of this contract that the caller may see, generated from the routes the server serves. Types of body fields and of answer fields are not stated unless a route converts them.",
            "x-obop-contract": contract,
        },
        "servers": [{"url": base}],
        "paths": paths,
        "components": {
            "securitySchemes": schemes,
            "schemas": {"Error": {
                "type": "object",
                "properties": {"error": {"type": "string"}, "code": {"type": "string"}, "hint": {"type": "string"}},
            }},
        },
    }))
}

/// The key of a request for the document of a contract: the bearer token.
fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// Who asks, as a principal: a service key of the contract itself, or what the REST door accepts
/// (a person, an agent). A core key, and a key of another contract, are refused.
fn caller(state: &HttpState, contract: &str, h: &HeaderMap) -> Result<Principal, AuthRejection> {
    let token = bearer(h).ok_or(AuthRejection::Unauthorized)?;
    if state.auth.is_service_key(token) {
        let via = format!("openapi-{contract}");
        return match state.auth.resolve_service(
            token,
            ServiceUse {
                contract: Some(contract),
                via: &via,
            },
        ) {
            Ok(p) => Ok(p),
            Err(ServiceError::Unknown) => Err(AuthRejection::Unauthorized),
            Err(ServiceError::WrongSurface) => Err(AuthRejection::ServiceNotHere),
            Err(ServiceError::RateLimited { retry_after }) => {
                Err(AuthRejection::RateLimited(retry_after))
            }
            Err(ServiceError::Unavailable(why)) => Err(AuthRejection::Unavailable(why)),
        };
    }
    state.auth_api(h).map(|(p, _)| p)
}

/// `GET /api/openapi-<contract>.json`.
pub(crate) fn serve(
    state: &HttpState,
    file: &str,
    method: &axum::http::Method,
    h: &HeaderMap,
    not_found: fn() -> Response,
) -> Response {
    let Some(contract) = file
        .strip_prefix("openapi-")
        .and_then(|f| f.strip_suffix(".json"))
        .filter(|c| contract_ok(c))
    else {
        return not_found();
    };
    if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return api_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "method not allowed",
            "method_not_allowed",
            "The contract document is read with GET.",
        );
    }
    let p = match caller(state, contract, h) {
        Ok(p) => p,
        Err(rej) => return rej.into_response(),
    };
    let entries = state.routes.get().map_or_else(Vec::new, |m| {
        entries(m.trees.iter().map(|t| t.as_ref()), contract)
    });
    // A principal that holds the group of no keyed route of the contract is told what a stranger
    // is told of a contract that does not exist.
    let allowed = entries
        .iter()
        .any(|e| e.route.access == Access::Service && p.allows(&e.route.group));
    let doc = allowed
        .then(|| {
            document(&entries, contract, &state.mcp.base_url(h), |r| {
                r.access == Access::Open || p.allows(&r.group)
            })
        })
        .flatten();
    let Some(doc) = doc else {
        return not_found();
    };
    let mut resp = axum::Json(doc).into_response();
    let hs = resp.headers_mut();
    hs.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    hs.insert(header::VARY, HeaderValue::from_static("Authorization"));
    if let Ok(v) = HeaderValue::from_str(contract) {
        hs.insert("x-obop-contract", v);
    }
    resp
}
