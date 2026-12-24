//! The hosted-plan routes of the control plane (D110, D114): the plan table, Stripe's webhook,
//! paying for an instance, the billing portal, plan changes and the AI allowance. The handlers
//! are thin: the platform decides, these map its answers to statuses.

use super::{Api, bearer, blocking, err};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value as J, json};

/// Why a webhook was not applied. The status tells Stripe whether to try again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    /// The signature did not hold (400: a retry would fail the same way).
    Unauthorized,
    Malformed,
    /// The store was busy: nothing was recorded, the sender should retry (503).
    Unavailable(String),
    /// Anything else that did not apply (500, retried by the sender).
    Failed(String),
    /// Billing is not set up on this control plane.
    NotConfigured,
}

fn answer(r: Result<J, String>) -> Response {
    match r {
        Ok(j) => Json(j).into_response(),
        Err(e) if e == "not signed in" => err(StatusCode::UNAUTHORIZED, e),
        Err(e) if e == "no such instance" => err(StatusCode::NOT_FOUND, e),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

/// `GET /api/platform/plans`: the table. Public and cacheable for a minute.
pub(crate) async fn p_plans(State(api): Api) -> Response {
    blocking(move || match api.plans() {
        Ok(j) => ([("cache-control", "public, max-age=60")], Json(j)).into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, e),
    })
    .await
}

/// `POST /api/platform/stripe/webhook`: the raw body, checked against `Stripe-Signature`.
pub(crate) async fn p_stripe_webhook(State(api): Api, h: HeaderMap, body: Bytes) -> Response {
    if body.len() > 256 * 1024 {
        return err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the body is too large".to_string(),
        );
    }
    blocking(move || {
        let header = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        match api.stripe_webhook(&header, &body) {
            Ok(()) => Json(json!({"received": true})).into_response(),
            Err(HookError::Unauthorized) => {
                err(StatusCode::BAD_REQUEST, "invalid signature".to_string())
            }
            Err(HookError::Malformed) => {
                err(StatusCode::BAD_REQUEST, "malformed event".to_string())
            }
            Err(HookError::NotConfigured) => {
                err(StatusCode::NOT_FOUND, "billing is not set up".to_string())
            }
            Err(HookError::Unavailable(e)) => (
                StatusCode::SERVICE_UNAVAILABLE,
                [("retry-after", "5")],
                Json(json!({"error": e})),
            )
                .into_response(),
            Err(HookError::Failed(e)) => {
                eprintln!("platform: a Stripe event could not be applied: {e}");
                err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the event could not be applied".to_string(),
                )
            }
        }
    })
    .await
}

pub(crate) async fn p_billing_portal(
    State(api): Api,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    blocking(move || answer(api.billing_portal(bearer(&h), &id))).await
}

/// `POST /api/platform/instances/{id}/pay`: where the person can pay what the instance waits for.
pub(crate) async fn p_pay(State(api): Api, h: HeaderMap, Path(id): Path<String>) -> Response {
    blocking(move || answer(api.pay(bearer(&h), &id))).await
}

pub(crate) async fn p_change_plan(
    State(api): Api,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<J>,
) -> Response {
    blocking(move || answer(api.change_plan(bearer(&h), &id, b["plan"].as_str().unwrap_or(""))))
        .await
}

/// `POST /api/platform/instances/{id}/subscribe`: a free trial gets a payment page.
pub(crate) async fn p_subscribe(
    State(api): Api,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<J>,
) -> Response {
    blocking(move || answer(api.subscribe(bearer(&h), &id, b["plan"].as_str().unwrap_or("")))).await
}

pub(crate) async fn p_ai_usage(State(api): Api, h: HeaderMap, Path(id): Path<String>) -> Response {
    blocking(move || answer(api.ai_usage(bearer(&h), &id))).await
}
