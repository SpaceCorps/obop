//! Who answers a route: the command of the instance, or a fixed upstream service (D102 R3,
//! Decision 15).
//!
//! A build marks some routes (and the fallback of a tree) as able to be answered by an upstream
//! service, with the owner each starts with. The owner is then a record of the model `route_owner`,
//! one per route, read on every request, so that an operator's flip takes effect on the next
//! request and needs no redeploy. This module holds the names both sides share: the model, the
//! group of the operators, the shape of a target and the one function that reads an owner. The
//! forwarding itself is in `obop-http`, the commands that flip are in `obop-pkg`.

use obop_storage::Backend;

/// The model that holds the owner of each route that can be forwarded. One record per target, the
/// id of the record is the id of the target.
pub const MODEL: &str = "route_owner";
/// The group whose direct holders may flip an owner. `platform.admin` holds every group by the
/// rule of `Principal::allows`, and does not count here: the commands ask for the group itself
/// (Q147).
pub const OPERATOR_GROUP: &str = "routes.operator";

/// The command of the instance answers.
pub const LOCAL: &str = "local";
/// The upstream service answers.
pub const UPSTREAM: &str = "upstream";

/// The id of the target that is the fallback of a tree. A route id never holds a colon, so the two
/// cannot clash.
pub fn fallback_id(prefix: &str) -> String {
    format!("{prefix}:fallback")
}

/// The key in the shared store where a server process writes the state of the breaker of the
/// tree's upstream whenever it changes, so that `route_owner.list` can show it from any process.
pub fn breaker_key(prefix: &str) -> String {
    format!("routes.breaker:{prefix}")
}

/// How many days after a day ends its counts of a route are kept (D102 Decision 17). A count is
/// stored with an expiry of this many days after the end of its UTC day; the sweep of the server
/// (`HttpState::sweep_route_counters`, at start and every hour) and the housekeeping of the
/// shared store (`purge_expired`) then remove the row.
pub const COUNTER_DAYS: u64 = 28;

/// The caller of a route that has no key (`anonymous`), a key obop does not know and could not tag
/// (`unknown`), a key at a door it is not for (`refused`) or a store that did not answer
/// (`unavailable`, never counted). A known caller is the id of its service account
/// (`service:<name>`), and an unknown key that could be tagged is `unknown:` and 8 hexadecimal
/// digits (D102 Decision 17, Q149).
pub const CALLER_UNKNOWN: &str = "unknown";

/// `YYYYMMDD` of a Unix time, in UTC.
pub fn day_of(secs: u64) -> String {
    crate::audit::rfc3339(secs)[..10].replace('-', "")
}

/// The key of a count in the shared store: the calls of `route` on `day` (`YYYYMMDD`) that `owner`
/// (`local` or `upstream`) answered, and with `who`, the calls of one caller. One definition for
/// the server that writes the counts and the command that reads them.
pub fn calls_key(day: &str, route: &str, owner: &str, who: Option<&str>) -> String {
    match who {
        Some(w) => format!("routes.calls:{day}:{route}:{owner}:{w}"),
        None => format!("routes.calls:{day}:{route}:{owner}"),
    }
}

/// The days that `routes status` adds up: today and the 27 days before it, newest first. A count
/// is kept until 28 days after its day ends, so every one of these is still there.
pub fn window_days(now_secs: u64) -> Vec<String> {
    (0..COUNTER_DAYS)
        .map(|i| day_of(now_secs.saturating_sub(i * 86_400)))
        .collect()
}

/// A route of a mounted tree, as `obop routes status` and the contract documents know it. Data
/// only: the commands that read it live here, below the server (D102 R5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteFacts {
    pub id: String,
    /// The prefix of the tree.
    pub tree: String,
    pub contract: String,
    /// `GET`, `POST`, and so on, in the order the route declares them.
    pub methods: Vec<String>,
    /// The path below `/api/<tree>`.
    pub path: String,
    /// The group the route asks of the account; empty for an open route.
    pub group: String,
    /// The route has no key (`auth = none`).
    pub open: bool,
    /// The limit per address and day of an open route; `None` is no limit.
    pub limit_per_day: Option<u32>,
    /// Who answers when no record says otherwise, for a route an upstream service can answer
    /// (`local` or `upstream`); `None` for a route only the instance answers.
    pub start: Option<String>,
}

/// Something an upstream service can answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTarget {
    /// The route id, or [`fallback_id`] of the tree.
    pub id: String,
    /// The prefix of the tree.
    pub tree: String,
    /// Whether this is the fallback of the tree (the paths no route of the tree owns).
    pub fallback: bool,
    /// The owner when no record says otherwise: [`LOCAL`] or [`UPSTREAM`].
    pub start: String,
    /// Whether a method other than GET and HEAD is forwarded for it.
    pub relay_writes: bool,
    /// Whether it answers a method other than GET and HEAD at all.
    pub writes: bool,
}

/// Where an owner was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The operator's record.
    Record,
    /// The owner the build declared, no record exists.
    Start,
}

/// The owner of a target now: the record if there is one, else the owner the build started it
/// with. A record that holds anything but [`LOCAL`] or [`UPSTREAM`] is an error and not a guess,
/// and so is a store that refuses the read: the caller answers 503, because a guess could send a
/// write to the service the operator just left.
pub fn owner_of(backend: &dyn Backend, id: &str, start: &str) -> Result<(String, Source), String> {
    match backend.get(MODEL, id)? {
        None => Ok((start.to_string(), Source::Start)),
        Some(f) => match f.get("owner").and_then(|v| v.as_str()) {
            Some(o @ (LOCAL | UPSTREAM)) => Ok((o.to_string(), Source::Record)),
            _ => Err(format!(
                "the record of the route {id} holds no owner that is local or upstream"
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_storage::Fields;
    use serde_json::json;

    fn target() -> RouteTarget {
        RouteTarget {
            id: "notices.list".into(),
            tree: "ext".into(),
            fallback: false,
            start: UPSTREAM.into(),
            relay_writes: false,
            writes: false,
        }
    }

    #[test]
    fn no_record_means_the_owner_the_build_started_with() {
        let db = obop_storage::open("memory:").unwrap();
        assert_eq!(
            owner_of(&*db, &target().id, &target().start).unwrap(),
            (UPSTREAM.to_string(), Source::Start)
        );
    }

    #[test]
    fn a_record_wins_and_a_bad_record_is_an_error_not_a_guess() {
        let db = obop_storage::open("memory:").unwrap();
        let mut f = Fields::new();
        f.insert("owner".into(), json!("local"));
        db.insert(MODEL, "notices.list", &f).unwrap();
        assert_eq!(
            owner_of(&*db, &target().id, &target().start).unwrap(),
            (LOCAL.to_string(), Source::Record)
        );
        let mut g = Fields::new();
        g.insert("owner".into(), json!("both"));
        db.update(MODEL, "notices.list", &g).unwrap();
        assert!(owner_of(&*db, &target().id, &target().start).is_err());
    }

    #[test]
    fn the_fallback_id_cannot_be_a_route_id() {
        assert_eq!(fallback_id("ext"), "ext:fallback");
        assert!(fallback_id("ext").contains(':'));
    }
}
