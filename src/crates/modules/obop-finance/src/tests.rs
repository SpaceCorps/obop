#[test]
fn rounding_is_half_up_in_integers() {
    use crate::time_billing::{amount_of, hours_of};
    assert_eq!(amount_of(1, 90).unwrap(), 2); // 1.5 up
    assert_eq!(amount_of(1, 89).unwrap(), 1); // 1.48 down
    assert_eq!(hours_of(90).unwrap().to_string(), "1.50");
    assert!(amount_of(i64::MAX, i64::MAX).is_err());
}

#[test]
fn expense_refusals_are_translated() {
    for lang in obop_commands::locale::LANGUAGES {
        let t = crate::expense_policy::refusal_text(Some(lang));
        assert!(!t.is_empty());
        if lang != "en" {
            assert_ne!(t, crate::expense_policy::refusal_text(None), "{lang}");
            assert_ne!(
                crate::expense_policy::frozen_employee_text(Some(lang)),
                crate::expense_policy::frozen_employee_text(None),
                "{lang}"
            );
        }
    }
}

#[test]
fn vat_rounds_half_up_and_checks_overflow() {
    assert_eq!(crate::invoice_posting::vat_of(2, 2500).unwrap(), 1); // 0.5 up
    assert_eq!(crate::invoice_posting::vat_of(1, 2500).unwrap(), 0); // 0.25 down
    assert!(crate::invoice_posting::vat_of(i64::MAX, 20_000).is_err());
}

#[test]
fn posting_refusals_are_translated() {
    for lang in obop_commands::locale::LANGUAGES {
        let t = crate::invoice_posting::post_refusal(
            Some(lang),
            Some(("2026-09-10", "September")),
            "x",
        );
        assert!(
            t.contains("2026-09-10") && t.contains("September"),
            "{lang}: {t}"
        );
        let g = crate::invoice_posting::post_refusal(Some(lang), None, "the cause");
        assert!(g.contains("the cause"), "{lang}: {g}");
        if lang != "en" {
            assert_ne!(
                t,
                crate::invoice_posting::post_refusal(None, Some(("2026-09-10", "September")), "x")
            );
        }
    }
}

/// The receivable is the invoice total plus VAT (the invoice shows no VAT, docs/ISSUES.md U14):
/// what the settings say about it must not claim it is the invoice total.
#[test]
fn the_settings_say_the_receivable_is_the_total_plus_vat() {
    let m = crate::invoice_posting::module();
    let d = m.models[1]
        .fields
        .iter()
        .find(|f| f.name == "receivable_account")
        .unwrap()
        .description;
    assert!(d.contains("plus VAT"), "{d}");
    let page =
        include_str!("../../../../web/apps/backoffice/src/apps/accounting/BookingSettings.tsx");
    assert!(
        !page.contains("Debited with the invoice total.\""),
        "the hint"
    );
    assert!(page.contains("invoice total plus VAT"), "the hint");
}

/// The wrapper that keeps the employee of a submitted claim judges a name an agent sends in clear
/// as a change, right or wrong: the agent is shown the name masked.
#[test]
fn a_submitted_claim_confirms_no_guess_of_its_employee() {
    use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
    use obop_registry::{FieldDef as F, ModelDef, Module};
    use obop_types::DataClass;
    use std::sync::Arc;

    const U: &str = "expenses.user";
    let f =
        |name: &'static str, personal: bool| F::new(name, "d", DataClass::Internal, personal, U);
    let claim = Module {
        id: "expenses_test".into(),
        name: "Claims".into(),
        models: vec![ModelDef {
            name: "expenses_expense",
            description: "d",
            read_group: U,
            write_group: U,
            access: None,
            fields: vec![
                f("title", false),
                f("employee", true),
                f("state", false).select(&["draft", "submitted"]),
            ],
            commands: vec![],
            ext: Default::default(),
        }],
        ..Module::default()
    };
    let store = Store::open("memory:").unwrap();
    let d = Arc::new(Dispatcher::new());
    d.register_crud(&claim, &store);
    crate::register(&d, &store);
    let person = Principal::user("ann", &[U]);
    let agent = Principal::agent("ann/agent", &[U], &[U]);
    let call = |who: &Principal, vault: &mut Vault, c: &str, input: Value| {
        d.call(Surface::Rest, who, vault, c, &input)
            .map(|r| r.value)
    };
    let row = |fields: &[(&str, &str)]| {
        Value::Map(
            fields
                .iter()
                .map(|(k, v)| (k.to_string(), Value::text(v)))
                .collect(),
        )
    };
    let text = |v: &Value, k: &str| match v {
        Value::Map(m) => match &m[k] {
            Value::Text(t) => t.clone(),
            other => panic!("{k}: {other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let made = call(
        &person,
        &mut Vault::new(),
        "expenses_expense.create",
        row(&[
            ("title", "Taxi"),
            ("employee", "bob"),
            ("state", "submitted"),
        ]),
    )
    .unwrap();
    let id = text(&made, "id");
    let mut vault = Vault::new();
    let mut ask = |name: &str| {
        let input = row(&[("id", &id), ("employee", name)]);
        match call(&agent, &mut vault, "expenses_expense.update", input) {
            Ok(_) => "ok".to_string(),
            Err(CallError::Handler(m)) => m,
            Err(other) => format!("{other:?}"),
        }
    };
    let right = ask("bob");
    assert_eq!(right, ask("carol"));
    assert_ne!(right, "ok");
    // The token the agent was shown still stands for the claim as it is.
    let seen = call(
        &agent,
        &mut vault,
        "expenses_expense.get",
        row(&[("id", &id)]),
    )
    .unwrap();
    let back = row(&[("id", &id), ("employee", &text(&seen, "employee"))]);
    call(&agent, &mut vault, "expenses_expense.update", back).unwrap();
}
