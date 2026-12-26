//! The decimals of a currency are its ISO 4217 minor unit, the same in the shop and in the back
//! office (M176, M182, M002). One list holds both: the back office's own test reads it too.

use obop_registry::limits::ISO_4217;
use obop_site_render::i18n::{Lang, fmt_money, minor_digits};
use std::collections::BTreeMap;

fn iso_list() -> BTreeMap<&'static str, u32> {
    const FIXTURE: &str =
        include_str!("../../../../../web/packages/ui/src/i18n/currency-decimals.fixtures.json");
    let groups: BTreeMap<String, String> = serde_json::from_str(FIXTURE).unwrap();
    let mut out = BTreeMap::new();
    for (digits, codes) in groups {
        for code in codes.split_whitespace() {
            let code: &'static str = ISO_4217
                .iter()
                .find(|c| **c == code)
                .unwrap_or_else(|| panic!("{code} is not a currency the server accepts"));
            out.insert(code, digits.parse().unwrap());
        }
    }
    out
}

#[test]
fn the_shop_counts_the_decimals_of_iso_4217_for_every_currency() {
    let list = iso_list();
    assert_eq!(
        list.len(),
        ISO_4217.len(),
        "the list names every currency once"
    );
    let wrong: Vec<String> = list
        .iter()
        .filter(|(c, d)| minor_digits(c) != **d)
        .map(|(c, d)| format!("{c}: {} not {d}", minor_digits(c)))
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn an_amount_is_written_with_the_decimals_of_its_currency() {
    assert_eq!(fmt_money(Lang::En, 1500, "XOF"), "XOF\u{a0}1,500");
    assert_eq!(fmt_money(Lang::En, 1500, "BIF"), "BIF\u{a0}1,500");
    assert_eq!(fmt_money(Lang::En, 12_345, "CLF"), "CLF\u{a0}1.2345");
    assert_eq!(fmt_money(Lang::En, 500_000, "HUF"), "HUF\u{a0}5,000.00");
}
