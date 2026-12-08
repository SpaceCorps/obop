//! Paths in a read (D105 Decision 6): the in-memory evaluator's way to read `r1.r2.f`, which is
//! also the oracle that the join of the database is tested against.
//!
//! A path is followed hop by hop through the store, under the caller's visibility: a hop leads to
//! the record its reference names when that record exists, is of the model the field refers to
//! and meets that model's row rule for the caller (the gate); otherwise the path is empty for the
//! row. The row itself stays, which is the `LEFT JOIN` whose `ON` holds the target's rule.
//!
//! The value is then put into the row under the path's own text (`customer.region`), where the
//! conditions, the order keys and the groups of `Query` read it as they read any field. No model
//! has a field with a dot in its name, so the value cannot collide with one. [`strip`] takes the
//! values out again before a row is shown.

use super::Actor;
use super::access::Gate;
use super::unit::{R, Reads};
use crate::query::{PathInfo, Query};
use obop_registry::ModelDef;
use obop_storage::Fields;
use serde_json::Value as J;
use std::collections::HashMap;
use std::sync::Arc;

/// The non-empty text of a field, which is what a reference names.
fn reference<'f>(rec: &'f Fields, field: &str) -> Option<&'f str> {
    match rec.get(field) {
        Some(J::String(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

/// The record a path ends on, or `None` when a hop leads nowhere the caller may see.
fn follow(
    info: &PathInfo,
    row: &Fields,
    reads: &dyn Reads,
    look: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    gate: &Gate<'_>,
    seen: &mut HashMap<(String, String), Option<Fields>>,
) -> R<Option<(String, Fields)>> {
    let mut at: Option<(String, Fields)> = None;
    for hop in &info.hops {
        let rec = match &at {
            Some((_, f)) => f,
            None => row,
        };
        let Some(id) = reference(rec, hop.via).map(str::to_string) else {
            return Ok(None);
        };
        let key = (hop.model.to_string(), id.clone());
        let next = match seen.get(&key) {
            Some(v) => v.clone(),
            None => {
                // A failed read is an error of the call, not a hidden record: the answer would
                // be wrong, not shorter.
                let v = match look(hop.model) {
                    Some(def) => reads
                        .get(hop.model, &id)?
                        .filter(|rec| gate.visible(&def, rec)),
                    None => None,
                };
                seen.insert(key, v.clone());
                v
            }
        };
        let Some(next) = next else {
            return Ok(None);
        };
        at = Some((id, next));
    }
    Ok(at)
}

/// Put the value of every path of `q` into each row, under the path's text. A path that is empty
/// for a row leaves no value.
pub(crate) fn fill(
    q: &Query,
    reads: &dyn Reads,
    look: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    actor: &Actor,
    rows: &mut [(String, Fields)],
) -> R<()> {
    if !q.has_paths() {
        return Ok(());
    }
    let gate = Gate::new(reads, look, actor);
    let mut seen: HashMap<(String, String), Option<Fields>> = HashMap::new();
    for (name, info) in q.paths() {
        for (_, row) in rows.iter_mut() {
            let value = follow(info, row, reads, look, &gate, &mut seen)?.and_then(|(id, rec)| {
                if info.leaf == "id" {
                    Some(J::String(id))
                } else {
                    rec.get(&info.leaf).filter(|v| !v.is_null()).cloned()
                }
            });
            match value {
                Some(v) => {
                    row.insert(name.clone(), v);
                }
                // An empty path leaves nothing under its name, even when a stored record has a
                // key of that spelling: the join returns NULL there.
                None => {
                    row.remove(name);
                }
            }
        }
    }
    Ok(())
}

/// Take the values of paths out of the rows (`fill` put them there for the evaluator).
pub(crate) fn strip(rows: &mut [(String, Fields)]) {
    for (_, f) in rows.iter_mut() {
        if f.keys().any(|k| k.contains('.')) {
            f.retain(|k, _| !k.contains('.'));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use crate::engine::unit::Plain;
    use crate::query::PathEnv;
    use obop_registry::{Access, FieldDef, FieldKind};
    use obop_types::DataClass;
    use obop_values::Zones;

    fn f(name: &'static str) -> FieldDef {
        FieldDef::new(name, "d", DataClass::None, false, "t.user")
    }

    /// A node that its owner sees, with a reference to its parent node.
    fn node() -> Arc<ModelDef> {
        Arc::new(ModelDef {
            name: "t_node",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                f("label"),
                f("owner"),
                f("up_id").reference("t_node"),
                f("rank").kind(FieldKind::Number),
            ],
            commands: vec![],
            access: Some(Access {
                own: Some("owner"),
                ..Access::default()
            }),
            ext: Default::default(),
        })
    }

    fn rec(pairs: &[(&str, J)]) -> Fields {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn query(def: &ModelDef, names: &[&str]) -> Query {
        let lookup = |n: &str| (n == "t_node").then(node);
        let env = PathEnv {
            lookup: &lookup,
            may_list: &|_| true,
            usable: &|_, _| true,
        };
        let filter = names
            .iter()
            .map(|n| {
                Value::map([
                    ("field", Value::text(n)),
                    ("op", Value::text("is_null")),
                    ("value", Value::Bool(true)),
                ])
            })
            .collect();
        Query::parse_with(
            def,
            &Value::map([("filter", Value::List(filter))]),
            &|_| true,
            &Zones::default(),
            Some(&env),
        )
        .unwrap()
    }

    fn actor(id: &str, admin: bool) -> Actor {
        Actor {
            id: id.into(),
            admin,
            ..Actor::default()
        }
    }

    #[test]
    fn a_path_is_read_hop_by_hop_under_the_callers_visibility() {
        let def = node();
        let lookup = |n: &str| (n == "t_node").then(node);
        let b = obop_storage::open("memory:").unwrap();
        // n1 root (ann); n2 below it (bob, so ann may not see it); n3 below n2 (ann); n4 below
        // n1 (ann); n5 an empty reference; n6 a dangling one.
        for (id, label, owner, up) in [
            ("n1", "root", "ann", None),
            ("n2", "mid", "bob", Some("n1")),
            ("n3", "leaf", "ann", Some("n2")),
            ("n4", "kid", "ann", Some("n1")),
            ("n5", "empty", "ann", Some("")),
            ("n6", "dangling", "ann", Some("zz")),
        ] {
            let mut r = rec(&[
                ("label", label.into()),
                ("owner", owner.into()),
                ("rank", 7.into()),
            ]);
            if let Some(u) = up {
                r.insert("up_id".into(), u.into());
            }
            b.insert("t_node", id, &r).unwrap();
        }
        let reads = Plain(&*b);
        let q = query(
            &def,
            &["up_id.label", "up_id.up_id.label", "up_id.rank", "up_id.id"],
        );
        let value = |who: &Actor, id: &str, path: &str| {
            let mut rows: Vec<(String, Fields)> = reads.all("t_node").unwrap();
            fill(&q, &reads, &lookup, who, &mut rows).unwrap();
            let row = rows.iter().find(|(i, _)| i == id).unwrap();
            row.1.get(path).cloned()
        };
        let ann = actor("ann", false);
        // n4 reaches n1, which ann sees.
        assert_eq!(value(&ann, "n4", "up_id.label"), Some(J::from("root")));
        assert_eq!(value(&ann, "n4", "up_id.rank"), Some(J::from(7)));
        assert_eq!(value(&ann, "n4", "up_id.id"), Some(J::from("n1")));
        // n3 reaches n2, which ann may not see: the path is empty, and so is the next hop, even
        // though n1 behind it is visible.
        assert_eq!(value(&ann, "n3", "up_id.label"), None);
        assert_eq!(value(&ann, "n3", "up_id.id"), None);
        assert_eq!(value(&ann, "n3", "up_id.up_id.label"), None);
        // An empty, a dangling and a missing reference.
        for id in ["n1", "n5", "n6"] {
            assert_eq!(value(&ann, id, "up_id.label"), None, "{id}");
        }
        // The administrator reaches every hop.
        let root = actor("", true);
        assert_eq!(value(&root, "n3", "up_id.label"), Some(J::from("mid")));
        assert_eq!(
            value(&root, "n3", "up_id.up_id.label"),
            Some(J::from("root"))
        );
        assert_eq!(value(&root, "n6", "up_id.label"), None);
        // `strip` takes the paths out of a row and leaves the fields.
        let mut rows = reads.all("t_node").unwrap();
        fill(&q, &reads, &lookup, &root, &mut rows).unwrap();
        assert!(rows.iter().any(|(_, f)| f.keys().any(|k| k.contains('.'))));
        strip(&mut rows);
        assert!(rows.iter().all(|(_, f)| f.keys().all(|k| !k.contains('.'))));
        assert!(rows.iter().all(|(_, f)| f.contains_key("label")));
    }

    #[test]
    fn a_wrong_type_at_the_end_or_on_the_way_is_empty() {
        let def = node();
        let lookup = |n: &str| (n == "t_node").then(node);
        let b = obop_storage::open("memory:").unwrap();
        b.insert(
            "t_node",
            "a",
            &rec(&[("owner", "ann".into()), ("label", 5.into())]),
        )
        .unwrap();
        b.insert(
            "t_node",
            "b",
            &rec(&[("owner", "ann".into()), ("up_id", 5.into())]),
        )
        .unwrap();
        b.insert(
            "t_node",
            "c",
            &rec(&[("owner", "ann".into()), ("up_id", "a".into())]),
        )
        .unwrap();
        let reads = Plain(&*b);
        let q = query(&def, &["up_id.label"]);
        let mut rows = reads.all("t_node").unwrap();
        fill(&q, &reads, &lookup, &actor("ann", false), &mut rows).unwrap();
        let get = |id: &str| {
            rows.iter()
                .find(|(i, _)| i == id)
                .unwrap()
                .1
                .get("up_id.label")
                .cloned()
        };
        // A number is a value of the field as stored; it is the query that reads it as a kind.
        assert_eq!(get("c"), Some(J::from(5)));
        // A reference that is not text names nothing.
        assert_eq!(get("b"), None);
        assert_eq!(get("a"), None);
    }

    #[test]
    fn a_stored_key_spelled_like_a_path_is_not_read_as_its_value() {
        let def = node();
        let lookup = |n: &str| (n == "t_node").then(node);
        let b = obop_storage::open("memory:").unwrap();
        b.insert(
            "t_node",
            "n2",
            &rec(&[("owner", "bob".into()), ("label", "hidden".into())]),
        )
        .unwrap();
        b.insert(
            "t_node",
            "n3",
            &rec(&[
                ("owner", "ann".into()),
                ("up_id", "n2".into()),
                ("up_id.label", "STALE".into()),
            ]),
        )
        .unwrap();
        let reads = Plain(&*b);
        let q = query(&def, &["up_id.label"]);
        let mut rows = reads.all("t_node").unwrap();
        fill(&q, &reads, &lookup, &actor("ann", false), &mut rows).unwrap();
        let row = rows.iter().find(|(i, _)| i == "n3").unwrap();
        // The target is hidden from ann, so the path is empty, whatever the record stores.
        assert_eq!(row.1.get("up_id.label"), None);
    }

    /// Reads that fail for one record, as a full pool or a transient fault would.
    struct Failing<'a>(Plain<'a>, &'a str);
    impl Reads for Failing<'_> {
        fn get(&self, model: &str, id: &str) -> R<Option<Fields>> {
            if id == self.1 {
                return Err("store fault".into());
            }
            self.0.get(model, id)
        }
        fn find(&self, model: &str, field: &str, value: &J) -> R<Vec<(String, Fields)>> {
            self.0.find(model, field, value)
        }
        fn find_unique(
            &self,
            model: &str,
            fields: &[&str],
            values: &[J],
        ) -> R<Vec<(String, Fields)>> {
            self.0.find_unique(model, fields, values)
        }
        fn all(&self, model: &str) -> R<Vec<(String, Fields)>> {
            self.0.all(model)
        }
    }

    #[test]
    fn a_failed_read_of_a_hop_is_an_error_and_not_a_hidden_record() {
        let def = node();
        let lookup = |n: &str| (n == "t_node").then(node);
        let b = obop_storage::open("memory:").unwrap();
        b.insert(
            "t_node",
            "n1",
            &rec(&[("owner", "ann".into()), ("label", "root".into())]),
        )
        .unwrap();
        b.insert(
            "t_node",
            "n4",
            &rec(&[("owner", "ann".into()), ("up_id", "n1".into())]),
        )
        .unwrap();
        let reads = Failing(Plain(&*b), "n1");
        let q = query(&def, &["up_id.label"]);
        let mut rows = Plain(&*b).all("t_node").unwrap();
        let err = fill(&q, &reads, &lookup, &actor("ann", false), &mut rows).unwrap_err();
        assert!(err.contains("store fault"), "{err}");
    }
}
