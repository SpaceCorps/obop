//! What the probe module serves and reaches besides its model, for the tests of the `Build` hooks
//! (D102 R1 and R3, D101 N1): one route tree with one route, and one native provider. Written as a
//! customer's crate would write them: against `obop-http`, `obop-connectors` and `obop-types`
//! (for `DataClass`) only. The example binary (`main.rs`) and the integration test
//! `tests/native_build_hooks.rs` both include this file.

use obop_connectors::Provider;
use obop_connectors::session::SessionPurpose;
use obop_http::passthrough::{Owner, Upstream};
use obop_http::routes::{KeyReader, Route, RouteTree, Verb};
use obop_types::DataClass;

/// The header the callers of the probe's routes put their key in.
pub const KEY_HEADER: &str = "x-probe-key";

/// The tree: `GET /api/probe-api/notes` answers the probe's notes (`probe_note.list`) to a
/// service key of the contract `probe-notes@1` read from `X-Probe-Key`. The route can be handed
/// to an upstream service and starts with obop answering it, so the server builds the upstream
/// service and never calls it unless an operator flips the route.
pub fn tree() -> RouteTree {
    RouteTree::new("probe", "probe-api")
        .reader(KeyReader::header(KEY_HEADER))
        .upstream(Upstream::new("https://upstream.example.test"))
        .route(
            Route::new(
                "probe.notes",
                "probe-notes@1",
                Verb::Get,
                "/notes",
                "probe_note.list",
                "probe.reader",
            )
            .pass_through(Owner::Local),
        )
}

/// A tree that is declared without a fault but fails the full check of `obop serve`: its route
/// calls a command that no module has.
pub fn broken_tree() -> RouteTree {
    RouteTree::new("probe", "probe-api").route(Route::new(
        "probe.notes",
        "probe-notes@1",
        Verb::Get,
        "/notes",
        "probe_note.no_such_command",
        "probe.reader",
    ))
}

/// A native provider of the build: a read-only document service at one exact host.
pub fn provider() -> Provider {
    let mut p = Provider::native(
        "probe_docs",
        "Probe document service",
        vec!["docs.example.test"],
    );
    p.direction = "inbound";
    p.max_classes = vec![DataClass::None, DataClass::PublicDirectory];
    p.sessions = vec![SessionPurpose::inbound(
        "docs.read",
        "Read the public documents of the operator",
        &[DataClass::PublicDirectory],
        true,
    )];
    p
}
