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
