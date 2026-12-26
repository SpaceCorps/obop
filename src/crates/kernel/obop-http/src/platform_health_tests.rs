//! The health routes of the control plane (I6): `/healthz` and `/readyz` on `platform_router`.

use super::*;
use axum::body::Body;
use axum::http::Request as HttpRequest;
use plane_counts::{PlaneCounts, PlaneGauges};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tower::ServiceExt;

#[derive(Default)]
struct Plane {
    down: AtomicBool,
    /// How often the records were read for the metrics.
    readings: AtomicU64,
}

impl PlatformApi for Plane {
    fn signup(&self, _: &str, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn login(&self, _: &str, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn me(&self, _: &str) -> Result<String, String> {
        Err("no".into())
    }
    fn list(&self, _: &str) -> Result<Vec<J>, String> {
        Ok(Vec::new())
    }
    fn create(&self, _: &str, _: &str) -> Result<J, String> {
        Err("no".into())
    }
    fn delete(&self, _: &str, _: &str) -> Result<J, String> {
        Err("no".into())
    }
    fn ready(&self) -> Result<(), String> {
        if self.down.load(Ordering::Relaxed) {
            Err("connection refused (127.0.0.1:5432)".into())
        } else {
            Ok(())
        }
    }
    fn counts(&self) -> Option<PlaneCounts> {
        Some(PlaneCounts {
            webhooks: vec![("applied", 2), ("failed", 0)],
            setup_attempts_failed: vec![("yes", 8), ("no", 0)],
            setups_failed: vec![("yes", 1), ("no", 0)],
            signups_refused: 3,
            alerts: vec![("late_payment", 1)],
        })
    }
    fn gauges(&self) -> Option<PlaneGauges> {
        if self.down.load(Ordering::Relaxed) {
            return None;
        }
        Some(PlaneGauges {
            instances: vec![("running", 1 + self.readings.fetch_add(1, Ordering::Relaxed))],
            key_changes_waiting: 1,
            key_change_oldest_age: 90,
            subscription_ends_waiting: 2,
            trial_places: Some((2, 5)),
            comparisons: vec![("services", 60)],
            differences: vec![("services", 1)],
        })
    }
}

async fn get_text(r: &Router, path: &str) -> (StatusCode, String) {
    let req = HttpRequest::builder()
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let resp = r.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn the_control_plane_answers_healthz_and_readyz_with_its_database() {
    let plane = Arc::new(Plane::default());
    let r = platform_router(plane.clone(), None);
    assert_eq!(
        get_text(&r, "/healthz").await,
        (StatusCode::OK, "{\"status\":\"ok\"}".to_string())
    );
    assert_eq!(
        get_text(&r, "/readyz").await,
        (StatusCode::OK, "{\"status\":\"ready\"}".to_string())
    );
    plane.down.store(true, Ordering::Relaxed);
    let (s, body) = get_text(&r, "/readyz").await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("database unreachable"), "{body}");
    assert!(!body.contains("127.0.0.1"), "no host in the answer: {body}");
    // The process itself still answers.
    assert_eq!(get_text(&r, "/healthz").await.0, StatusCode::OK);
}

async fn get_with(r: &Router, path: &str, bearer: Option<&str>) -> (StatusCode, String) {
    let mut b = HttpRequest::builder().uri(path);
    if let Some(t) = bearer {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let resp = r
        .clone()
        .oneshot(b.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

#[tokio::test]
async fn the_control_plane_serves_metrics_to_whoever_the_operator_opened_them_to() {
    let plane = Arc::new(Plane::default());
    // Closed by default, as on an instance: the route answers as if it did not exist.
    let closed = platform_router(plane.clone(), None);
    assert_eq!(
        get_with(&closed, "/metrics", None).await.0,
        StatusCode::NOT_FOUND
    );
    let token = "plane-metrics-token-0123456789";
    // `platform serve` passes the forum and status routes as `extra`: they are counted too.
    let extra = Router::new().route("/forum-probe", axum::routing::get(|| async { "ok" }));
    let r =
        platform_router_with_metrics(plane.clone(), None, ops::MetricsAccess::token(token), extra);
    assert_eq!(
        get_with(&r, "/metrics", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get_with(&r, "/metrics", Some("wrong-token-0123456789"))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    // Three answered requests before the scrape are counted, the merged route's one included.
    get_text(&r, "/healthz").await;
    get_text(&r, "/readyz").await;
    get_text(&r, "/forum-probe").await;
    let (s, body) = get_with(&r, "/metrics", Some(token)).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    for series in [
        "obop_build_info{core_version=",
        "obop_process_uptime_seconds ",
        "obop_http_request_duration_seconds_count ",
        "obop_db_up 1",
        "obop_db_ping_seconds ",
    ] {
        assert!(body.contains(series), "{series} missing:\n{body}");
    }
    let twoxx: u64 = body
        .lines()
        .find_map(|l| l.strip_prefix("obop_http_requests_total{class=\"2xx\"} "))
        .and_then(|n| n.parse().ok())
        .unwrap();
    assert_eq!(twoxx, 3, "{body}");
    plane.down.store(true, Ordering::Relaxed);
    let (_, body) = get_with(&r, "/metrics", Some(token)).await;
    assert!(body.contains("obop_db_up 0"), "{body}");
    assert!(
        !body.contains("127.0.0.1"),
        "no host in the metrics: {body}"
    );
}

#[tokio::test]
async fn the_control_plane_serves_what_it_counts_about_its_own_work() {
    let token = "plane-metrics-token-0123456789";
    let open = |plane: Arc<Plane>| {
        platform_router_with_metrics(plane, None, ops::MetricsAccess::token(token), Router::new())
    };
    let plane = Arc::new(Plane::default());
    let r = open(plane.clone());
    let (_, body) = get_with(&r, "/metrics", Some(token)).await;
    for line in [
        "# TYPE obop_platform_webhooks_total counter",
        "obop_platform_webhooks_total{result=\"applied\"} 2",
        "obop_platform_webhooks_total{result=\"failed\"} 0",
        "obop_platform_setup_attempts_failed_total{paid=\"yes\"} 8",
        "obop_platform_setups_failed_total{paid=\"yes\"} 1",
        "obop_platform_signups_refused_total 3",
        "obop_platform_alerts_total{about=\"late_payment\"} 1",
        "# TYPE obop_platform_instances gauge",
        "obop_platform_instances{status=\"running\"} 1",
        "obop_platform_key_changes_waiting 1",
        "obop_platform_key_change_oldest_age_seconds 90",
        "obop_platform_subscription_ends_waiting 2",
        "obop_platform_trial_places_used 2",
        "obop_platform_trial_places 5",
        "obop_platform_comparison_age_seconds{what=\"services\"} 60",
        "obop_platform_comparison_differences{what=\"services\"} 1",
    ] {
        assert!(body.lines().any(|l| l == line), "{line} missing:\n{body}");
    }
    // Reading the records goes through every instance: scrapes close together share one reading.
    get_with(&r, "/metrics", Some(token)).await;
    assert_eq!(plane.readings.load(Ordering::Relaxed), 1);
    // Records that cannot be read give no number, and what the process counted itself stays.
    plane.down.store(true, Ordering::Relaxed);
    let (s, body) = get_with(&open(plane), "/metrics", Some(token)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(body.contains("obop_db_up 0"), "{body}");
    assert!(!body.contains("obop_platform_instances"), "{body}");
    assert!(
        body.contains("obop_platform_signups_refused_total 3"),
        "{body}"
    );
}
