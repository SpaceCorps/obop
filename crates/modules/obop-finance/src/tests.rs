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
