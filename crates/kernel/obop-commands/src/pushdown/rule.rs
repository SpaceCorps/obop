//! The row rule of a model (D58) compiled into the `WHERE` of the query (D76 Decision 6): an exact
//! mirror of `Gate::grants`, which stays the definition.
//!
//! The facts about the caller (administrator, the groups held, an empty id) are folded in when
//! the rule is compiled, so the statement carries no session state and the caller's id only as a
//! bound value. The compiler is default-deny: a model with a rule and no branch that grants is
//! `FALSE`, and a branch it cannot compile makes the whole rule not compilable. In this package
//! that is a computed `public_field` (the small own-record subset S0 and the `Residual` form of
//! the decision, re-checked by the gate on an over-fetched superset, are the next package), and
//! the caller then evaluates the query in memory as before.
//!
//! `via` becomes a nested `EXISTS` over the parent, at most `MAX_HOPS` deep, the budget of the
//! gate: a parent reached at depth `d` follows its own `via` only while `d < MAX_HOPS`.

use super::{Cmd, mutant};
use crate::engine::Actor;
use crate::engine::access::MAX_HOPS;
use obop_registry::{Access, ModelDef};
use obop_storage::spec::{CmpOp, Col, Ident, Pred, Slot, Val};
use std::sync::Arc;

/// Why a rule was not compiled.
pub(crate) type NotCompiled = &'static str;

/// The rule of `def` for `actor`, as a condition on the record.
pub(crate) fn compile(
    def: &ModelDef,
    actor: &Actor,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
) -> Result<Pred, NotCompiled> {
    match &def.access {
        Some(a) if !a.is_empty() && !actor.admin => grants(def, a, actor, lookup, 0),
        _ => Ok(Pred::True),
    }
}

fn ident(name: &str) -> Result<Ident, NotCompiled> {
    Ident::new(name).map_err(|_| "a name of the rule is not an identifier")
}

fn grants(
    def: &ModelDef,
    a: &Access,
    actor: &Actor,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    hops: usize,
) -> Result<Pred, NotCompiled> {
    if !mutant(Cmd::SeeAllIgnored) && a.see_all.iter().any(|g| actor.holds(g)) {
        return Ok(Pred::True);
    }
    let mut any = Vec::new();
    if let Some(f) = a.own
        && !actor.id.is_empty()
    {
        if mutant(Cmd::OwnIgnoresActor) {
            any.push(Pred::IsNull {
                col: Col::Field {
                    slot: Slot::Str,
                    field: ident(f)?,
                },
                null: false,
            });
        }
        any.push(Pred::Cmp {
            col: Col::Field {
                slot: Slot::Str,
                field: ident(f)?,
            },
            op: CmpOp::Eq,
            val: Val::Text(actor.id.clone()),
        });
    }
    if let Some(f) = a.public_field {
        if def
            .fields
            .iter()
            .any(|d| d.name == f && d.computed.is_some())
        {
            return Err("the public field is computed");
        }
        // `rec.get(f) == Some(&J::Bool(true))`, whatever the field's kind.
        any.push(Pred::Cmp {
            col: Col::Field {
                slot: Slot::Bool,
                field: ident(f)?,
            },
            op: CmpOp::Eq,
            val: Val::Bool(true),
        });
    }
    if let Some(f) = a.shared_with
        && !actor.id.is_empty()
    {
        any.push(Pred::Member {
            field: ident(f)?,
            who: actor.id.clone(),
        });
    }
    let max_hops = if mutant(Cmd::FiveHops) {
        MAX_HOPS + 1
    } else {
        MAX_HOPS
    };
    if let Some(f) = a.via
        && hops < max_hops
        && let Some(parent) = def
            .fields
            .iter()
            .find(|d| d.name == f)
            .and_then(|d| d.kind.target())
            .and_then(lookup)
    {
        let skip_group = mutant(Cmd::ViaIgnoresReadGroup);
        // A parent of a model the caller may not read is not visible to them (the gate's rule).
        if skip_group || parent.read_group == def.read_group || actor.holds(parent.read_group) {
            let inner = match &parent.access {
                Some(pa) if !pa.is_empty() => grants(&parent, pa, actor, lookup, hops + 1)?,
                // A parent without rules must merely exist.
                _ => Pred::True,
            };
            if inner != Pred::False {
                any.push(Pred::Parent {
                    via: ident(f)?,
                    model: ident(parent.name)?,
                    pred: Box::new(inner),
                });
            }
        }
    }
    Ok(Pred::or(any))
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_registry::{FieldDef, FieldKind};
    use obop_types::DataClass;

    fn f(name: &'static str) -> FieldDef {
        FieldDef::new(name, "d", DataClass::None, false, "t.user")
    }

    fn project() -> Arc<ModelDef> {
        Arc::new(ModelDef {
            name: "t_project",
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            fields: vec![
                f("owner"),
                f("open").kind(FieldKind::Bool),
                f("members").kind(FieldKind::LongText),
            ],
            commands: vec![],
            access: Some(Access {
                own: Some("owner"),
                public_field: Some("open"),
                shared_with: Some("members"),
                see_all: vec!["t.manager"],
                via: None,
            }),
            ext: Default::default(),
        })
    }

    fn task(read_group: &'static str) -> ModelDef {
        ModelDef {
            name: "t_task",
            description: "d",
            read_group,
            write_group: "t.user",
            fields: vec![f("project_id").reference("t_project")],
            commands: vec![],
            access: Some(Access {
                via: Some("project_id"),
                ..Access::default()
            }),
            ext: Default::default(),
        }
    }

    fn actor(id: &str, groups: &[&str], admin: bool) -> Actor {
        Actor {
            id: id.into(),
            admin,
            groups: groups.iter().map(|g| g.to_string()).collect(),
            ..Actor::default()
        }
    }

    #[test]
    fn the_facts_of_the_caller_are_folded_in() {
        let p = project();
        let look = |n: &str| (n == "t_project").then(project);
        // The administrator and the holder of see_all see everything; no SQL is needed.
        assert_eq!(compile(&p, &actor("", &[], true), &look), Ok(Pred::True));
        assert_eq!(
            compile(&p, &actor("mia", &["t.manager"], false), &look),
            Ok(Pred::True)
        );
        // An empty id owns nothing and is in no list: only the public flag is left.
        let nobody = compile(&p, &actor("", &[], false), &look).unwrap();
        assert!(
            matches!(
                nobody,
                Pred::Cmp {
                    val: Val::Bool(true),
                    ..
                }
            ),
            "{nobody:?}"
        );
        // Ann: her own, the public ones and the shared ones; her id is a bound value.
        let ann = compile(&p, &actor("ann", &[], false), &look).unwrap();
        let Pred::Or(branches) = &ann else {
            panic!("{ann:?}")
        };
        assert_eq!(branches.len(), 3);
        assert!(matches!(&branches[2], Pred::Member { who, .. } if who == "ann"));
        // A model without rules is not restricted.
        let mut open = (*p).clone();
        open.access = None;
        assert_eq!(
            compile(&open, &actor("ann", &[], false), &look),
            Ok(Pred::True)
        );
    }

    #[test]
    fn via_follows_the_parent_and_its_read_group() {
        let look = |n: &str| (n == "t_project").then(project);
        let ann = actor("ann", &["t.user"], false);
        let t = compile(&task("t.user"), &ann, &look).unwrap();
        assert!(matches!(&t, Pred::Parent { model, .. } if model.as_str() == "t_project"));
        // The parent's model has another read group that the caller does not hold: no branch.
        let other = compile(&task("t.other"), &actor("ann", &["t.other"], false), &look).unwrap();
        assert_eq!(other, Pred::False);
        // Held: the branch is back.
        let both = compile(
            &task("t.other"),
            &actor("ann", &["t.other", "t.user"], false),
            &look,
        )
        .unwrap();
        assert!(matches!(both, Pred::Parent { .. }));
        // A parent model that is not registered grants nothing.
        let none = compile(&task("t.user"), &ann, &|_| None).unwrap();
        assert_eq!(none, Pred::False);
    }

    #[test]
    fn a_rule_with_no_branch_that_grants_is_false() {
        // Default deny (D58, D76 Decision 6): the rule is a list of ways in, and a caller who has
        // none of them gets `FALSE`, never an unrestricted read. Each way alone, and none.
        let look = |_: &str| None;
        let only = |access: Access| {
            let mut m = (*project()).clone();
            m.access = Some(access);
            m
        };
        let nobody = actor("", &["t.user"], false);
        let ann = actor("ann", &["t.user"], false);
        for access in [
            Access {
                own: Some("owner"),
                ..Access::default()
            },
            Access {
                shared_with: Some("members"),
                ..Access::default()
            },
            Access {
                see_all: vec!["t.manager"],
                ..Access::default()
            },
            Access {
                via: Some("owner"),
                ..Access::default()
            },
        ] {
            let m = only(access.clone());
            assert_eq!(
                compile(&m, &nobody, &look),
                Ok(Pred::False),
                "no id and no group: {access:?}"
            );
        }
        // An id with only `see_all` that she is not in, or only a parent that does not exist.
        let see_only = only(Access {
            see_all: vec!["t.manager"],
            ..Access::default()
        });
        assert_eq!(compile(&see_only, &ann, &look), Ok(Pred::False));
        let via_only = only(Access {
            via: Some("owner"),
            ..Access::default()
        });
        assert_eq!(compile(&via_only, &ann, &look), Ok(Pred::False));
        // The administrator is the one caller no branch applies to.
        assert_eq!(
            compile(&see_only, &actor("", &[], true), &look),
            Ok(Pred::True)
        );
    }

    #[test]
    fn a_computed_public_field_is_not_compiled() {
        let mut p = (*project()).clone();
        p.fields[1] = f("open").kind(FieldKind::Bool).computed("owner == \"x\"");
        let look = |_: &str| None;
        assert!(compile(&p, &actor("ann", &[], false), &look).is_err());
        // But the administrator's rule does not depend on it.
        assert_eq!(compile(&p, &actor("", &[], true), &look), Ok(Pred::True));
    }

    #[test]
    fn a_chain_of_parents_stops_at_the_hop_limit() {
        fn node() -> Arc<ModelDef> {
            Arc::new(ModelDef {
                name: "t_node",
                description: "d",
                read_group: "t.user",
                write_group: "t.user",
                fields: vec![f("owner"), f("parent_id").reference("t_node")],
                commands: vec![],
                access: Some(Access {
                    own: Some("owner"),
                    via: Some("parent_id"),
                    ..Access::default()
                }),
                ext: Default::default(),
            })
        }
        let look = |n: &str| (n == "t_node").then(node);
        let p = compile(&node(), &actor("ann", &[], false), &look).unwrap();
        fn depth(p: &Pred) -> usize {
            match p {
                Pred::Parent { pred, .. } => 1 + depth(pred),
                Pred::Or(ps) | Pred::And(ps) => ps.iter().map(depth).max().unwrap_or(0),
                _ => 0,
            }
        }
        assert_eq!(depth(&p), MAX_HOPS);
    }
}
