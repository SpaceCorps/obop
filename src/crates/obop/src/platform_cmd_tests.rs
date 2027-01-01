//! `OBOP_COMMUNITY`: the switch that leaves the forum and the status page out of
//! `obop platform serve` (OR-53).

use crate::platform_cmd::{community_on, retired_site_routes};

#[test]
fn the_forum_and_the_status_page_run_unless_the_operator_switches_them_off() {
    // As before this switch existed: not set, or set to anything that does not say no.
    for on in [
        None,
        Some(""),
        Some("1"),
        Some("on"),
        Some("yes"),
        Some("true"),
        Some("banana"),
    ] {
        assert!(community_on(on), "{on:?} leaves them on");
    }
    // Off, in the words an operator reaches for, in any case and with spaces around.
    for off in ["0", "off", "OFF", "false", "False", "no", "No", "  0  "] {
        assert!(!community_on(Some(off)), "{off:?} switches them off");
    }
}

#[test]
fn public_retirement_redirects_require_an_explicit_operator_opt_in() {
    assert!(retired_site_routes(Some("1")));
    for other in [None, Some(""), Some("0"), Some("yes"), Some("obop.dev")] {
        assert!(!retired_site_routes(other));
    }
}
