//! `crm`: leads and opportunities.

use obop_commands::{Dispatcher, Store, Value};
use obop_registry::ui::{ReportUi, UiSection};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, ModelUi, Module, ModuleMeta};
use obop_types::DataClass::*;

pub fn module() -> Module {
    let m = Module {
        id: "crm".into(),
        name: "CRM".into(),
        models: vec![
            ModelDef {
                name: "lead",
                description: "A prospective deal with a contact",
                read_group: "crm.user",
                write_group: "crm.user",
                access: Some(obop_registry::Access {
                    own: Some("salesperson"),
                    see_all: vec!["crm.manager"],
                    ..Default::default()
                }),
                fields: vec![
                    F::new(
                        "title",
                        "Short description of the opportunity",
                        None,
                        false,
                        "crm.user",
                    )
                    .required(),
                    F::new(
                        "party_id",
                        "The customer: the contact record that a quotation made from the lead is for",
                        None,
                        false,
                        "crm.user",
                    )
                    .reference("party"),
                    F::new(
                        "contact_name",
                        "Name of the contact person",
                        PublicDirectory,
                        true,
                        "crm.user",
                    ),
                    F::new(
                        "contact_email",
                        "Email of the contact person",
                        PublicDirectory,
                        true,
                        "crm.user",
                    )
                    .display("email"),
                    F::new(
                        "contact_phone",
                        "Phone number of the contact person",
                        PublicDirectory,
                        true,
                        "crm.user",
                    )
                    .display("tel"),
                    F::new(
                        "expected_revenue_minor",
                        "Expected revenue in minor units",
                        None,
                        false,
                        "crm.user",
                    )
                    .kind(FieldKind::Money),
                    F::new(
                        "expected_close",
                        "Day the deal is expected to close (YYYY-MM-DD)",
                        None,
                        false,
                        "crm.user",
                    )
                    .kind(FieldKind::Date)
                    .warn_before_days(7),
                    F::new(
                        "salesperson",
                        "Who is in charge of the lead (a user name); whoever makes it, unless given",
                        Internal,
                        true,
                        "crm.user",
                    )
                    .default_value("$user"),
                    F::new(
                        "notes",
                        "Free-text internal notes",
                        Internal,
                        true,
                        "crm.user",
                    )
                    .kind(FieldKind::LongText),
                    F::new(
                        "lost_reason",
                        "Why the opportunity was lost",
                        None,
                        false,
                        "crm.user",
                    )
                    .kind(FieldKind::LongText),
                    F::new(
                        "stage",
                        "Pipeline stage: new, qualified, won or lost",
                        None,
                        false,
                        "crm.user",
                    )
                    .select(&["new", "qualified", "won", "lost"])
                    .tones(&[
                        ("qualified", "info"),
                        ("won", "ok"),
                        ("lost", "bad"),
                    ]),
                ],
                commands: vec![
                    CommandDef::new(
                        "qualify",
                        "Move a new lead to the qualified stage",
                        "crm.user",
                    )
                    .transition("stage", Some("new"), "qualified")
                    .primary()
                    .done("Lead qualified"),
                    CommandDef::new("mark_won", "Move the lead to the won stage", "crm.user")
                        .transition("stage", Option::None, "won")
                        .primary()
                        .done("Marked as won"),
                    CommandDef::new("mark_lost", "Move the lead to the lost stage", "crm.user")
                        .transition("stage", Option::None, "lost")
                        .danger()
                        .confirm("Mark this lead as lost?")
                        .needs(&["lost_reason"])
                        .done("Marked as lost"),
                    CommandDef::new("reopen", "Move the lead back to the new stage", "crm.user")
                        .transition("stage", Option::None, "new"),
                ],
                ext: Default::default(),
            }
            .with_ui(ModelUi {
                title: Some("{title}".into()),
                subtitle: Some("{contact_name}".into()),
                list: vec![
                    "title".into(),
                    "party_id".into(),
                    "contact_name".into(),
                    "expected_revenue_minor".into(),
                    "expected_close".into(),
                    "stage".into(),
                ],
                card: vec![
                    "title".into(),
                    "contact_name".into(),
                    "expected_revenue_minor".into(),
                    "expected_close".into(),
                ],
                card_sum: Some("expected_revenue_minor".into()),
                quick_create: vec![
                    "title".into(),
                    "contact_name".into(),
                    "expected_revenue_minor".into(),
                ],
                sections: vec![UiSection {
                    label: "Why it was lost".into(),
                    fields: vec!["lost_reason".into()],
                    collapsed: false,
                    show_in: vec!["lost".into()],
                }],
                default_view: Some("kanban".into()),
                report: Some(ReportUi {
                    rows: Some("stage".into()),
                    cols: Option::None,
                    measure: Some("expected_revenue_minor".into()),
                }),
                ..Default::default()
            }),
        ],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Leads and opportunities through a pipeline from first contact to won or lost.",
            &["sales"],
            &["crm", "leads", "pipeline"],
            "crm",
            &["base"],
        )
        .home("lead"),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/en/crm.toml"),
        include_str!("../../../../packages/labels/de/crm.toml"),
        include_str!("../../../../packages/labels/fr/crm.toml"),
        include_str!("../../../../packages/labels/pl/crm.toml"),
        include_str!("../../../../packages/labels/fi/crm.toml"),
        include_str!("../../../../packages/labels/sv/crm.toml"),
        include_str!("../../../../packages/labels/es/crm.toml"),
    ])
}

pub fn register(d: &Dispatcher, store: &Store) {
    let m = module();
    d.register_crud(&m, store);
    for command in ["qualify", "mark_won", "mark_lost", "reopen"] {
        d.register_transition(&m, "lead", command, store);
    }
}

pub fn seed(store: &Store) -> String {
    store
        .insert(
            "lead",
            [
                ("salesperson".to_string(), Value::text("dev-sales")),
                ("title".to_string(), Value::text("Annual support contract")),
                ("contact_name".to_string(), Value::text("Grace Example")),
                (
                    "contact_email".to_string(),
                    Value::text("grace@example.test"),
                ),
                ("expected_revenue_minor".to_string(), Value::Int(500_000)),
                ("stage".to_string(), Value::text("qualified")),
            ]
            .into(),
        )
        .expect("seed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_commands::Vault;
    use obop_commands::{Principal, Surface};

    #[test]
    fn passes_gate() {
        assert!(obop_registry::check_module(&module()).is_empty());
    }

    /// The list, the board and the form colour a lead whose closing day is past or near (U210).
    #[test]
    fn expected_close_warns_a_week_ahead() {
        let m = module();
        let lead = m.models.iter().find(|x| x.name == "lead").expect("lead");
        let close = lead
            .fields
            .iter()
            .find(|f| f.name == "expected_close")
            .expect("expected_close");
        assert_eq!(
            close.hints.as_ref().and_then(|h| h.ui.warn_before_days),
            Some(7)
        );
    }

    #[test]
    fn mark_won_changes_stage() {
        let (d, s) = (Dispatcher::new(), Store::new());
        register(&d, &s);
        let id = seed(&s);
        let u = Principal::user("dev-sales", &["crm.user"]);
        let i = Value::map([("id", Value::text(&id))]);
        d.call(Surface::Cli, &u, &mut Vault::new(), "lead.mark_won", &i)
            .unwrap();
        assert_eq!(s.field("lead", &id, "stage"), Some(Value::text("won")));
    }

    fn call(
        d: &Dispatcher,
        p: &Principal,
        cmd: &str,
        input: Value,
    ) -> Result<obop_commands::Response, obop_commands::CallError> {
        d.call(Surface::Rest, p, &mut Vault::new(), cmd, &input)
    }

    /// The pipeline is governed (D48): a lead is created `new` and moves through the actions,
    /// which is also what a kanban drag does through `update`.
    #[test]
    fn stage_moves_only_along_the_declared_transitions() {
        let (d, s) = (Dispatcher::new(), Store::new());
        register(&d, &s);
        let u = Principal::user("u", &["crm.user"]);
        let made = |stage: Option<&str>| {
            let mut v = vec![("title", Value::text("Deal"))];
            if let Some(st) = stage {
                v.push(("stage", Value::text(st)));
            }
            call(
                &d,
                &u,
                "lead.create",
                Value::Map(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect()),
            )
        };
        for late in ["qualified", "won", "lost"] {
            assert!(
                matches!(made(Some(late)), Err(obop_commands::CallError::Handler(m)) if m.contains("starts as \"new\"")),
                "{late}"
            );
        }
        let Value::Map(lead) = made(Option::None).unwrap().value else {
            panic!()
        };
        let Value::Text(id) = lead["id"].clone() else {
            panic!()
        };
        assert_eq!(s.field("lead", &id, "stage"), Some(Value::text("new")));
        let set = |stage: &str| {
            call(
                &d,
                &u,
                "lead.update",
                Value::map([("id", Value::text(&id)), ("stage", Value::text(stage))]),
            )
        };
        // Kanban moves: new -> qualified -> won -> new (reopen).
        for stage in ["qualified", "won", "new"] {
            set(stage).unwrap_or_else(|e| panic!("{stage}: {e:?}"));
            assert_eq!(s.field("lead", &id, "stage"), Some(Value::text(stage)));
        }
        // Losing a deal needs a reason (`needs = ["lost_reason"]`): refused without one, and
        // accepted once the record has it.
        let e = set("lost");
        assert!(
            matches!(&e, Err(obop_commands::CallError::Handler(m)) if m.contains("needs lost_reason")),
            "{e:?}"
        );
        call(
            &d,
            &u,
            "lead.update",
            Value::map([
                ("id", Value::text(&id)),
                ("lost_reason", Value::text("Chose a cheaper offer")),
            ]),
        )
        .unwrap();
        set("lost").unwrap();
        assert_eq!(s.field("lead", &id, "stage"), Some(Value::text("lost")));
        // qualified is only reachable from new.
        let e = set("qualified");
        assert!(
            matches!(e, Err(obop_commands::CallError::Handler(m)) if m.contains("it can only go to: won, new")),
        );
        // Explicit actions agree with the implicit ones.
        call(
            &d,
            &u,
            "lead.reopen",
            Value::map([("id", Value::text(&id))]),
        )
        .unwrap();
        call(
            &d,
            &u,
            "lead.qualify",
            Value::map([("id", Value::text(&id))]),
        )
        .unwrap();
        assert!(
            call(
                &d,
                &u,
                "lead.qualify",
                Value::map([("id", Value::text(&id))])
            )
            .is_err(),
            "qualify only from new"
        );
    }
}
