//! What the control plane says about its own work on `GET /metrics` (D116): the numbers an alert
//! can use. The platform counts and reads (`PlatformApi::counts` and `PlatformApi::gauges`); this
//! writes them as Prometheus text.
//!
//! Every label value is a `&'static str`: a word written in the code. A name, an address or an
//! id of an instance or of a person cannot become one, and the number of series is fixed.
//!
//! The rules that watch these series are `src/deploy/control-plane.rules.yml`, and what each one
//! means and what to do about it is in `docs/DEPLOY.md`, "Watching the control plane".

use std::fmt::Write;

/// What this process has counted since it started. Like every counter of obop it begins at 0 with
/// the process, so the scraper sums the processes and copes with a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaneCounts {
    /// The webhooks of Stripe, by what became of them.
    pub webhooks: Vec<(&'static str, u64)>,
    /// The attempts at setting an instance up that failed, by whether it was paid for (`yes` or
    /// `no`). A paid one is tried six times.
    pub setup_attempts_failed: Vec<(&'static str, u64)>,
    /// The set-ups that were given up, by whether the instance was paid for (`yes` or `no`).
    pub setups_failed: Vec<(&'static str, u64)>,
    /// The sign-ups refused by the limit of the client address.
    pub signups_refused: u64,
    /// The `ALERT` lines, by what they are about.
    pub alerts: Vec<(&'static str, u64)>,
}

/// What the records say now. Reading it goes through every instance, so one reading is shared
/// by the scrapes of 15 seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaneGauges {
    /// The instances by status. A deleted one is not an instance any more and is not counted.
    pub instances: Vec<(&'static str, u64)>,
    /// The instances whose AI key still has to be changed at the llmproxy.
    pub key_changes_waiting: u64,
    /// How long the oldest of those changes has waited, in seconds (0 when none waits).
    pub key_change_oldest_age: u64,
    /// The instances whose subscription still has to be ended at Stripe.
    pub subscription_ends_waiting: u64,
    /// The places of the free trial that are taken and the places there are, while it is offered.
    pub trial_places: Option<(u64, u64)>,
    /// The comparisons this control plane runs, and the seconds since each one last succeeded.
    pub comparisons: Vec<(&'static str, u64)>,
    /// What each of them found the last time it succeeded: the things that only one side knows.
    pub differences: Vec<(&'static str, u64)>,
}

/// The header of one series and a line for each row. `label` is the name of the label whose
/// values the rows carry; a series with no label has one row and an empty `label`.
fn series(t: &mut String, name: &str, kind: &str, help: &str, label: &str, rows: &[(&str, u64)]) {
    let _ = writeln!(t, "# HELP {name} {help}");
    let _ = writeln!(t, "# TYPE {name} {kind}");
    for (value, n) in rows {
        let _ = if label.is_empty() {
            writeln!(t, "{name} {n}")
        } else {
            writeln!(t, "{name}{{{label}=\"{value}\"}} {n}")
        };
    }
}

/// The numbers of a control plane as `/metrics` prints them. A number that could not be read is
/// left out.
pub fn text(counts: Option<&PlaneCounts>, gauges: Option<&PlaneGauges>) -> String {
    let mut t = String::new();
    if let Some(c) = counts {
        render_counts(&mut t, c);
    }
    if let Some(g) = gauges {
        render_gauges(&mut t, g);
    }
    t
}

fn render_counts(t: &mut String, c: &PlaneCounts) {
    series(
        t,
        "obop_platform_webhooks_total",
        "counter",
        "Webhooks of Stripe by what became of them: applied, ignored (a type obop does not use), repeated (applied before), unmatched (no instance it belongs to), wrong_mode (test and live mixed up), bad_signature, malformed, unavailable (the database was busy, Stripe sends it again), failed (not applied, Stripe sends it again), not_set_up (this control plane has no Stripe settings) or unsigned (no signature at all: not sent by Stripe).",
        "result",
        &c.webhooks,
    );
    series(
        t,
        "obop_platform_setup_attempts_failed_total",
        "counter",
        "Attempts at setting an instance up that failed, by whether it was paid for (a paid one is tried six times within about an hour).",
        "paid",
        &c.setup_attempts_failed,
    );
    series(
        t,
        "obop_platform_setups_failed_total",
        "counter",
        "Instances whose set-up was given up, by whether they were paid for (paid=yes: a refund is due).",
        "paid",
        &c.setups_failed,
    );
    series(
        t,
        "obop_platform_signups_refused_total",
        "counter",
        "Sign-ups refused by the limit of the client address (OBOP_PLATFORM_SIGNUPS_PER_HOUR).",
        "",
        &[("", c.signups_refused)],
    );
    series(
        t,
        "obop_platform_alerts_total",
        "counter",
        "ALERT lines written to the log, by what they are about (a refused webhook is counted in obop_platform_webhooks_total).",
        "about",
        &c.alerts,
    );
}

fn render_gauges(t: &mut String, g: &PlaneGauges) {
    series(
        t,
        "obop_platform_instances",
        "gauge",
        "Instances by status, deleted ones left out (read at most every 15 seconds, as are the gauges below).",
        "status",
        &g.instances,
    );
    series(
        t,
        "obop_platform_key_changes_waiting",
        "gauge",
        "Instances whose AI key still has to be changed at the llmproxy.",
        "",
        &[("", g.key_changes_waiting)],
    );
    series(
        t,
        "obop_platform_key_change_oldest_age_seconds",
        "gauge",
        "How long the oldest waiting change of an AI key has waited (0 when none waits).",
        "",
        &[("", g.key_change_oldest_age)],
    );
    series(
        t,
        "obop_platform_subscription_ends_waiting",
        "gauge",
        "Instances whose subscription still has to be ended at Stripe (the customer is charged until it is).",
        "",
        &[("", g.subscription_ends_waiting)],
    );
    if let Some((used, places)) = g.trial_places {
        series(
            t,
            "obop_platform_trial_places_used",
            "gauge",
            "Free trials that hold a place now.",
            "",
            &[("", used)],
        );
        series(
            t,
            "obop_platform_trial_places",
            "gauge",
            "Free trials that may exist at once (OBOP_TRIAL_MAX_INSTANCES); absent when no trial is offered.",
            "",
            &[("", places)],
        );
    }
    if !g.comparisons.is_empty() {
        series(
            t,
            "obop_platform_comparison_age_seconds",
            "gauge",
            "Seconds since the control plane last compared its records with the other side without a fault, by what it compares (since the first try while it never has).",
            "what",
            &g.comparisons,
        );
    }
    if !g.differences.is_empty() {
        series(
            t,
            "obop_platform_comparison_differences",
            "gauge",
            "What the last comparison without a fault found on one side only, by what it compares (services: a service at the provider that belongs to no instance).",
            "what",
            &g.differences,
        );
    }
}
