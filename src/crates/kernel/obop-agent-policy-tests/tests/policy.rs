use obop_agent_policy::{Effect, Rules, Verdict, effect_of, may_use, verdict};

use Effect::{Commit, Draft, Read};
use Verdict::{Apply, Propose, Refuse};

#[test]
fn the_table_of_the_four_levels() {
    let table = [
        [Apply, Refuse, Refuse],
        [Apply, Apply, Refuse],
        [Apply, Propose, Propose],
        [Apply, Apply, Propose],
    ];
    for (level, row) in table.iter().enumerate() {
        let got = [Read, Draft, Commit].map(|e| verdict(level as u8, e));
        assert_eq!(&got, row, "level {level}");
    }
    // A number no level has changes nothing.
    assert_eq!(verdict(4, Draft), Refuse);
    assert_eq!(verdict(255, Commit), Refuse);
    assert_eq!(verdict(4, Read), Apply);
}

#[test]
fn a_name_that_is_not_a_read_or_a_draft_is_a_commit() {
    assert_eq!(effect_of("lead.list", false), Read);
    assert_eq!(effect_of("lead.history", false), Read);
    assert_eq!(effect_of("lead.create", false), Draft);
    assert_eq!(effect_of("lead.bulk_upsert", false), Draft);
    assert_eq!(effect_of("lead.create", true), Commit);
    assert_eq!(effect_of("lead.delete", false), Commit);
    assert_eq!(effect_of("lead.bulk_delete", false), Commit);
    assert_eq!(effect_of("invoice.post", false), Commit);
    assert_eq!(effect_of("odd", false), Commit);
}

/// Level 1 applies an edit and level 2 proposes it: the smaller number is not the stricter level,
/// so a cap takes the stricter answer for each kind of action.
#[test]
fn an_app_can_only_restrict_and_never_by_the_smaller_number() {
    let mut rules = Rules::at(2);
    rules.app_levels.insert("crm".into(), 1);
    assert_eq!(rules.verdict("crm", Read), Apply);
    assert_eq!(rules.verdict("crm", Draft), Propose, "not applied at once");
    assert_eq!(rules.verdict("crm", Commit), Refuse);
    assert_eq!(rules.verdict("sales", Draft), Propose);
    assert_eq!(rules.verdict("sales", Commit), Propose);

    // An app at a higher number than the instance loosens nothing.
    let mut rules = Rules::at(0);
    rules.app_levels.insert("crm".into(), 3);
    assert_eq!(rules.verdict("crm", Draft), Refuse);
    for instance in 0..4u8 {
        for app in 0..4u8 {
            let mut r = Rules::at(instance);
            r.app_levels.insert("x".into(), app);
            for e in [Read, Draft, Commit] {
                let got = r.verdict("x", e);
                assert!(got >= verdict(instance, e), "{instance} {app} {e:?}");
                assert!(got >= verdict(app, e), "{instance} {app} {e:?}");
            }
        }
    }
}

#[test]
fn no_level_of_its_own_leaves_a_token_as_it_is_but_apps_still_hold() {
    let mut rules = Rules::default();
    for e in [Read, Draft, Commit] {
        assert_eq!(rules.verdict("crm", e), Apply);
    }
    assert!(!rules.restricts_apps());
    rules.apps_off.insert("crm".into());
    rules.app_levels.insert("sales".into(), 0);
    assert!(rules.restricts_apps());
    assert_eq!(
        rules.verdict("crm", Read),
        Refuse,
        "off is off for reads too"
    );
    assert_eq!(rules.verdict("sales", Read), Apply);
    assert_eq!(rules.verdict("sales", Draft), Refuse);
    assert_eq!(rules.verdict("base", Commit), Apply);
    // A command of no app is held by the instance's level only.
    assert_eq!(rules.verdict("", Commit), Apply);
}

/// "Full" for an app is no restriction: under "as each token allows" it must not turn a commit
/// into a proposal.
#[test]
fn full_for_an_app_adds_nothing() {
    let mut rules = Rules::default();
    rules.app_levels.insert("crm".into(), 3);
    for e in [Read, Draft, Commit] {
        assert_eq!(rules.verdict("crm", e), Apply, "{e:?}");
    }
    assert!(!rules.restricts_apps());
    // A number no level has still changes nothing.
    rules.app_levels.insert("crm".into(), 4);
    assert_eq!(rules.verdict("crm", Commit), Refuse);
    assert!(rules.restricts_apps());
}

#[test]
fn who_may_use_ai() {
    let groups = |g: &[&str]| g.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let admin = "platform.admin";
    assert!(may_use(["crm.user"], admin, None));
    assert!(may_use([], admin, None));
    let only = groups(&["sales.user", "crm.manager"]);
    assert!(may_use(["base.user", "crm.manager"], admin, Some(&only)));
    assert!(!may_use(["base.user", "crm.user"], admin, Some(&only)));
    assert!(!may_use([], admin, Some(&only)));
    assert!(may_use([admin], admin, Some(&only)));
    // An empty list is administrators only, never everyone.
    assert!(!may_use(["crm.user"], admin, Some(&[])));
    assert!(may_use([admin], admin, Some(&[])));
}
