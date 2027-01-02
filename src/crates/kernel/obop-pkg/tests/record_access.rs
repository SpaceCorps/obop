//! A new record type must declare row rules or join a reviewed shared directory.
//! A blank access table or using the ordinary reader group as see_all is not a scope.

use obop_pkg::{Bundled, Manifest, Marketplace};
use std::collections::BTreeMap;

#[test]
fn every_bundled_record_has_a_scope() {
    // Shared within the role: books need complete entries and totals, resource
    // calendars and inventory need all locations, catalogs and directories
    // are referenced by multiple apps, and purchases of equipment are manager-only.
    let shared: &[(&str, &[&str])] = &[
        (
            "accounting.user",
            &[
                "accounting_account",
                "accounting_bank_statement_line",
                "accounting_fiscal_year",
                "accounting_journal",
                "accounting_move",
                "accounting_move_line",
                "accounting_period",
                "accounting_se_company",
                "accounting_se_vat_box",
                "accounting_se_vat_code",
                "accounting_se_vat_report",
                "accounting_se_vat_report_line",
                "accounting_se_voucher_series",
                "accounting_tax",
            ],
        ),
        ("appointments.user", &["appointments_resource"]),
        ("documents.user", &["documents_folder"]),
        ("ecommerce.manager", &["ecommerce_discount_use"]),
        (
            "ecommerce.user",
            &[
                "ecommerce_category",
                "ecommerce_discount_code",
                "ecommerce_listing",
                "ecommerce_listing_image",
                "ecommerce_listing_translation",
                "ecommerce_shipping_method",
                "ecommerce_tax_rate",
            ],
        ),
        (
            "equipment.manager",
            &[
                "equipment_price_change",
                "equipment_purchase",
                "equipment_purchase_line",
            ],
        ),
        ("equipment.user", &["equipment_category"]),
        ("events.door", &["events_category", "events_space"]),
        ("helpdesk.agent", &["helpdesk_sla"]),
        ("hr.user", &["hr_department", "hr_employee"]),
        (
            "inventory.user",
            &[
                "inventory_item",
                "inventory_location",
                "inventory_warehouse",
            ],
        ),
        (
            "manufacturing.user",
            &["manufacturing_bom", "manufacturing_bom_line"],
        ),
        ("planning.user", &["planning_role", "planning_template"]),
        ("pos.user", &["pos_config"]),
        ("purchase.user", &["purchase_vendor"]),
        ("sign.user", &["sign_template"]),
        ("subscriptions.user", &["subscriptions_plan"]),
        ("venue_bookings.booker", &["venue_bookings_stage"]),
        ("website.user", &["website_menu_item"]),
    ];
    let mut expected: BTreeMap<_, _> = shared
        .iter()
        .flat_map(|(group, models)| models.iter().map(move |name| (*name, *group)))
        .collect();
    for listing in Bundled.list().unwrap() {
        let module = Manifest::parse(&Bundled.fetch(&listing.id).unwrap())
            .unwrap()
            .to_module()
            .unwrap();
        let groups = module.permission_groups();
        for m in &module.models {
            let Some(access) = &m.access else {
                assert_eq!(
                    expected.remove(m.name),
                    Some(m.read_group),
                    "choose a scope for {}",
                    m.name
                );
                continue;
            };
            assert!(!access.is_empty(), "{}", m.name);
            for group in &access.see_all {
                assert_ne!(*group, m.read_group, "{}", m.name);
                assert!(groups.contains(group), "{}", m.name);
            }
        }
    }
    assert!(expected.is_empty(), "stale shared scopes: {expected:?}");
}
