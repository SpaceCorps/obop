//! Declared indexes in packages (D78 Decisions 1 and 2): what the parser and the install gate
//! accept and refuse, the caps with the messages that name the package and the model, the
//! automatic indexes, the desugaring of `unique`, and a fuzz of the `where` grammar.

use crate::manifest::Manifest;
use obop_registry::{IndexKind, ModelDef, check_module, index};

const HEAD: &str = "[module]\nid = \"mr\"\nversion = \"0.1.0\"\nname = \"Mr\"\ndescription = \"d\"\nlicense = \"MIT\"\nrequires_core = \"^0.2.3\"\n";

const FIELDS: &str = r#"
[[model.field]]
name = "room"
description = "d"
class = "none"

[[model.field]]
name = "notes"
description = "d"
class = "none"
kind = "longtext"

[[model.field]]
name = "day"
description = "d"
class = "none"
kind = "date"

[[model.field]]
name = "start"
description = "d"
class = "none"
kind = "number"

[[model.field]]
name = "end"
description = "d"
class = "none"
kind = "number"

[[model.field]]
name = "price"
description = "d"
class = "none"
kind = "decimal"
precision = 10
scale = 2

[[model.field]]
name = "state"
description = "d"
class = "none"
kind = "select"
options = ["open", "cancelled"]
"#;

fn model(name: &str, extra: &str) -> String {
    format!(
        "\n[[model]]\nname = \"{name}\"\ndescription = \"d\"\nread_group = \"mr.user\"\nwrite_group = \"mr.user\"\n{extra}{FIELDS}"
    )
}

/// The error of parsing, building and gating a package, or `None` when it is fine.
fn problem_of(text: &str) -> Option<String> {
    let m = match Manifest::parse(text) {
        Ok(m) => m,
        Err(e) => return Some(e),
    };
    match m.to_module() {
        Ok(module) => {
            let v = check_module(&module);
            (!v.is_empty()).then(|| {
                v.iter()
                    .map(|v| format!("{}: {}", v.path, v.problem))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
        }
        Err(e) => Some(e),
    }
}

fn problem(extra: &str) -> Option<String> {
    problem_of(&format!("{HEAD}{}", model("mr_slot", extra)))
}

fn module_of(text: &str) -> obop_registry::Module {
    Manifest::parse(text).unwrap().to_module().unwrap()
}

fn ix(fields: &str) -> String {
    format!("\n[[model.index]]\nfields = [{fields}]\n")
}

/// `n` different indexes over the fields of the test model.
fn distinct(n: usize) -> String {
    let fields = ["room", "day", "start", "end", "state"];
    let mut out = Vec::new();
    for f in fields {
        out.push(format!("\"{f}\""));
        out.push(format!("\"-{f}\""));
    }
    out.push("\"room\", \"day\"".into());
    out.push("\"day\", \"room\"".into());
    out.push("\"start\", \"end\"".into());
    out.push("\"end\", \"start\"".into());
    out.push("\"room\", \"-day\", \"start\"".into());
    out.push("\"-room\", \"day\", \"start\"".into());
    assert!(n <= out.len());
    out.iter().take(n).map(|f| ix(f)).collect()
}

#[test]
fn index_gate_refuses_13_per_model_and_61_per_package() {
    assert_eq!(problem(&distinct(12)), None);
    let e = problem(&distinct(13)).expect("13 indexes on one model are refused");
    assert!(e.contains("13 indexes") && e.contains("at most 12"), "{e}");

    // Five models of twelve are 60 (fine); a sixth index in a sixth model is 61.
    let pkg = |models: &[usize]| {
        let mut t = HEAD.to_string();
        for (i, n) in models.iter().enumerate() {
            let name = if i == 0 {
                "mr".to_string()
            } else {
                format!("mr_m{i}")
            };
            t.push_str(&model(&name, &distinct(*n)));
        }
        t
    };
    assert_eq!(problem_of(&pkg(&[12, 12, 12, 12, 12])), None);
    let e = problem_of(&pkg(&[12, 12, 12, 12, 12, 1])).expect("61 are refused");
    assert!(e.contains("61 indexes") && e.contains("at most 60"), "{e}");
}

#[test]
fn index_gate_names_model_and_package() {
    for (extra, needle) in [
        (ix("\"nope\""), "nope is not a field"),
        (ix("\"room\", \"room\""), "listed twice"),
        (ix("\"notes\""), "long text"),
        (
            ix("\"room\", \"day\", \"start\", \"end\", \"state\""),
            "1 to 4",
        ),
        (
            "\n[[model.index]]\nfields = [\"room\", \"day\"]\nkind = \"trigram\"\n".into(),
            "exactly one field",
        ),
        (
            "\n[[model.index]]\nfields = [\"day\"]\nkind = \"trigram\"\n".into(),
            "text or long text",
        ),
        (
            "\n[[model.index]]\nfields = [\"room\"]\nkind = \"members\"\n".into(),
            "kind must be btree or trigram",
        ),
    ] {
        let e = problem(&extra).unwrap_or_else(|| panic!("{needle} was accepted"));
        assert!(e.contains(needle), "{needle:?} not in {e}");
    }
    // The gate's own messages begin with the package and the model.
    let e = problem(&ix("\"nope\"")).unwrap();
    assert!(e.contains("mr.mr_slot"), "{e}");
    let many = problem(&distinct(13)).unwrap();
    assert!(
        many.contains("package mr") && many.contains("model mr_slot"),
        "{many}"
    );
}

#[test]
fn where_conditions_are_typed_and_capped() {
    let w = |conds: &str| format!("\n[[model.index]]\nfields = [\"room\"]\nwhere = [{conds}]\n");
    let ok = [
        "{ field = \"state\", op = \"ne\", value = \"cancelled\" }",
        "{ field = \"state\", op = \"in\", values = [\"open\", \"cancelled\"] }",
        "{ field = \"day\", op = \"is_null\" }",
        "{ field = \"day\", op = \"is_null\", value = false }",
        "{ field = \"start\", op = \"eq\", value = 5 }",
    ];
    for c in ok {
        assert_eq!(problem(&w(c)), None, "{c}");
    }
    for (c, needle) in [
        (
            "{ field = \"price\", op = \"eq\", value = \"1.00\" }",
            "decimal",
        ),
        (
            "{ field = \"state\", op = \"eq\", value = \"nope\" }",
            "must be of its kind",
        ),
        (
            "{ field = \"start\", op = \"eq\", value = \"x\" }",
            "must be of its kind",
        ),
        (
            "{ field = \"room\", op = \"eq\", value = \"a'b\" }",
            "must be of its kind",
        ),
        (
            "{ field = \"room\", op = \"eq\", value = \"a;b\" }",
            "must be of its kind",
        ),
        (
            "{ field = \"room\", op = \"like\", value = \"a\" }",
            "op must be",
        ),
        ("{ field = \"notes\", op = \"is_null\" }", "long text"),
        ("{ field = \"nope\", op = \"is_null\" }", "not a field"),
        (
            "{ field = \"room\", op = \"in\", values = [] }",
            "1 to 10 values",
        ),
        ("{ field = \"room\", op = \"eq\" }", "needs a value"),
    ] {
        let e = problem(&w(c)).unwrap_or_else(|| panic!("{c} was accepted"));
        assert!(e.contains(needle), "{needle:?} not in {e} for {c}");
    }
    let four = [ok[0], ok[2], ok[3], ok[4]].join(", ");
    let e = problem(&w(&four)).unwrap();
    assert!(e.contains("at most 3 conditions"), "{e}");
    let long = format!(
        "{{ field = \"room\", op = \"eq\", value = \"{}\" }}",
        "x".repeat(65)
    );
    assert!(problem(&w(&long)).is_some());
}

#[test]
fn index_gate_ceiling_counts_automatic() {
    // Thirteen ref fields are thirteen automatic indexes; with twelve declared that is 25.
    let mut refs = String::new();
    for i in 0..13 {
        refs.push_str(&format!(
            "\n[[model.field]]\nname = \"r{i}\"\ndescription = \"d\"\nclass = \"none\"\nkind = \"ref\"\nto = \"mr_slot\"\n"
        ));
    }
    let text = |declared: usize| {
        let extra = distinct(declared);
        format!(
            "{HEAD}\n[[model]]\nname = \"mr_slot\"\ndescription = \"d\"\nread_group = \"mr.user\"\nwrite_group = \"mr.user\"\n{extra}{FIELDS}{refs}"
        )
    };
    assert_eq!(problem_of(&text(11)), None, "13 + 11 = 24 is the ceiling");
    let e = problem_of(&text(12)).expect("13 + 12 = 25 is over");
    assert!(
        e.contains("25 indexes with the automatic ones") && e.contains("at most 24"),
        "{e}"
    );
}

fn defs(text: &str) -> ModelDef {
    module_of(text).models.remove(0)
}

fn has(auto: &[obop_registry::IndexDef], kind: IndexKind, field: &str) -> bool {
    auto.iter()
        .any(|d| d.kind == kind && d.cols.len() == 1 && d.cols[0].0 == field && d.filter.is_empty())
}

#[test]
fn automatic_indexes_cover_ref_own_shared_state_public() {
    let text = format!(
        "{HEAD}{}",
        model(
            "mr_slot",
            "\n[model.access]\nown = \"room\"\nshared_with = \"notes\"\npublic_field = \"open\"\n\n[[model.action]]\nname = \"cancel\"\ndescription = \"d\"\nfield = \"state\"\nfrom = \"open\"\nto = \"cancelled\"\n\n[[model.field]]\nname = \"parent\"\ndescription = \"d\"\nclass = \"none\"\nkind = \"ref\"\nto = \"mr_slot\"\n\n[[model.field]]\nname = \"open\"\ndescription = \"d\"\nclass = \"none\"\nkind = \"bool\"\n"
        )
    );
    let m = defs(&text);
    let auto = index::automatic(&m);
    assert!(has(&auto, IndexKind::Btree, "parent"), "{auto:?}");
    assert!(has(&auto, IndexKind::Btree, "room"), "access.own: {auto:?}");
    assert!(
        has(&auto, IndexKind::Members, "notes"),
        "shared_with: {auto:?}"
    );
    assert!(
        has(&auto, IndexKind::Btree, "open"),
        "public_field: {auto:?}"
    );
    assert!(has(&auto, IndexKind::Btree, "state"), "governed: {auto:?}");
    assert_eq!(auto.len(), 5, "{auto:?}");
    // A model that declares nothing and has no refs or rules has none.
    assert!(index::automatic(&defs(&format!("{HEAD}{}", model("mr_slot", "")))).is_empty());
    // A computed public_field has no index.
    let computed = format!(
        "{HEAD}{}",
        model(
            "mr_slot",
            "\n[model.access]\npublic_field = \"shown\"\n\n[[model.field]]\nname = \"shown\"\ndescription = \"d\"\nclass = \"none\"\nkind = \"bool\"\ncomputed = \"start > 1\"\n"
        )
    );
    // (the gate may refuse a computed bool; the definition is what is asked)
    if let Ok(m) = Manifest::parse(&computed).and_then(|m| m.to_module()) {
        assert!(index::automatic(&m.models[0]).is_empty());
    }
}

#[test]
fn declared_equal_to_automatic_is_not_counted() {
    let text = format!(
        "{HEAD}{}",
        model(
            "mr_slot",
            &format!(
                "{}\n[[model.field]]\nname = \"parent\"\ndescription = \"d\"\nclass = \"none\"\nkind = \"ref\"\nto = \"mr_slot\"\nindex = true\n",
                ix("\"parent\"")
            )
        )
    );
    let m = defs(&text);
    assert_eq!(m.ext.indexes.len(), 2, "both were declared");
    assert_eq!(index::automatic(&m).len(), 1);
    assert!(
        index::declared_effective(&m).is_empty(),
        "both equal the automatic one"
    );
    // A declared index that differs (descending) counts.
    let other = format!(
        "{HEAD}{}",
        model(
            "mr_slot",
            &format!(
                "{}\n[[model.field]]\nname = \"parent\"\ndescription = \"d\"\nclass = \"none\"\nkind = \"ref\"\nto = \"mr_slot\"\n",
                ix("\"-parent\"")
            )
        )
    );
    assert_eq!(index::declared_effective(&defs(&other)).len(), 1);
}

#[test]
fn index_true_on_a_field_is_one_ascending_btree() {
    let text = format!(
        "{HEAD}{}",
        model("mr_slot", "").replace(
            "name = \"room\"\ndescription = \"d\"",
            "name = \"room\"\nindex = true\ndescription = \"d\""
        )
    );
    let m = defs(&text);
    assert_eq!(m.ext.indexes.len(), 1);
    assert_eq!(m.ext.indexes[0].cols, vec![("room", false)]);
    assert_eq!(m.ext.indexes[0].kind, IndexKind::Btree);
    // On a long text field it is refused by the gate.
    let bad = format!(
        "{HEAD}{}",
        model("mr_slot", "").replace(
            "name = \"notes\"\ndescription = \"d\"",
            "name = \"notes\"\nindex = true\ndescription = \"d\""
        )
    );
    assert!(problem_of(&bad).unwrap().contains("long text"));
}

#[test]
fn unique_index_desugars_to_d57() {
    let text = format!(
        "{HEAD}{}",
        model(
            "mr_slot",
            "\n[[model.index]]\nfields = [\"room\", \"day\"]\nunique = true\n"
        )
    );
    let m = defs(&text);
    assert!(
        m.ext.indexes.is_empty(),
        "a unique index is not kept as an index"
    );
    let room = m.fields.iter().find(|f| f.name == "room").unwrap();
    let u = room.unique.as_ref().expect("room is unique");
    assert_eq!(u.with, ["day"]);
    // Not with where, not with trigram, not descending, not on a field that is unique already.
    for (extra, needle) in [
        (
            "\n[[model.index]]\nfields = [\"room\"]\nunique = true\nwhere = [{ field = \"state\", op = \"eq\", value = \"open\" }]\n",
            "no where",
        ),
        (
            "\n[[model.index]]\nfields = [\"room\"]\nunique = true\nkind = \"trigram\"\n",
            "btree",
        ),
        (
            "\n[[model.index]]\nfields = [\"-room\"]\nunique = true\n",
            "no direction",
        ),
        (
            "\n[[model.index]]\nfields = [\"nope\"]\nunique = true\n",
            "not a field",
        ),
    ] {
        let e = problem(extra).unwrap_or_else(|| panic!("{extra} was accepted"));
        assert!(e.contains(needle), "{needle:?} not in {e}");
    }
    let twice = format!(
        "{HEAD}{}",
        model(
            "mr_slot",
            "\n[[model.index]]\nfields = [\"room\"]\nunique = true\n\n[[model.index]]\nfields = [\"room\", \"day\"]\nunique = true\n"
        )
    );
    assert!(problem_of(&twice).unwrap().contains("already unique"));
}

#[test]
fn unknown_index_keys_are_refused() {
    // The keys are unknown to a core that does not have them (deny_unknown_fields): the same
    // refusal is what an older core gives, and `requires_core` says which core has them.
    for extra in [
        "\n[[model.index]]\nfields = [\"room\"]\nextra = 1\n",
        "\n[[model.index]]\nkind = \"btree\"\n",
        "\n[[model.index]]\nfields = [\"room\"]\nwhere = [{ field = \"state\", op = \"eq\", value = \"open\", more = 1 }]\n",
    ] {
        assert!(problem(extra).is_some(), "{extra}");
    }
}

/// A small deterministic generator, so a failure repeats.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[(self.next() as usize) % v.len()]
    }
}

#[test]
fn where_grammar_refuses_injection() {
    let hostile = [
        "'",
        "''",
        "\"",
        ";",
        "--",
        "/*",
        "*/",
        "\\",
        ")",
        "(",
        "%",
        "_",
        " OR 1=1",
        "x'; DROP TABLE obop_record; --",
        "a",
        "b",
        "open",
        "cancelled",
        "é",
        "\n",
        "\t",
        "$1",
        "||",
        "::int",
        "{",
        "}",
        "[",
        "]",
        ",",
        "é-x",
        "\u{0}",
        "0",
        "-1",
    ];
    let fields = [
        "room", "day", "start", "state", "price", "notes", "nope", "x'y", "a b", "-room", "",
    ];
    let ops = ["eq", "ne", "in", "is_null", "like", "'"];
    let kinds = ["btree", "trigram", "members", "gin"];
    let mut rng = Rng(7);
    let (mut accepted, mut refused) = (0, 0);
    for _ in 0..1000 {
        let mut idx = String::from("\n[[model.index]]\n");
        let nf = 1 + (rng.next() % 3) as usize;
        let fs: Vec<String> = (0..nf)
            .map(|_| format!("{:?}", rng.pick(&fields)))
            .collect();
        idx.push_str(&format!("fields = [{}]\n", fs.join(", ")));
        if rng.next().is_multiple_of(4) {
            idx.push_str(&format!("kind = {:?}\n", rng.pick(&kinds)));
        }
        let nw = (rng.next() % 5) as usize;
        let ws: Vec<String> = (0..nw)
            .map(|_| {
                let v = format!("{}{}", rng.pick(&hostile), rng.pick(&hostile));
                format!(
                    "{{ field = {:?}, op = {:?}, value = {:?}, values = [{:?}, {:?}] }}",
                    rng.pick(&fields),
                    rng.pick(&ops),
                    v,
                    v,
                    rng.pick(&hostile)
                )
            })
            .collect();
        if nw > 0 {
            idx.push_str(&format!("where = [{}]\n", ws.join(", ")));
        }
        let text = format!("{HEAD}{}", model("mr_slot", &idx));
        match Manifest::parse(&text).and_then(|m| m.to_module()) {
            Err(_) => refused += 1,
            Ok(module) => {
                if !check_module(&module).is_empty() {
                    refused += 1;
                    continue;
                }
                accepted += 1;
                // What the gate lets through holds only names and values of the grammar.
                for d in &module.models[0].ext.indexes {
                    for (c, _) in &d.cols {
                        assert!(
                            c.bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                            "{c:?} in {text}"
                        );
                    }
                    for cond in &d.filter {
                        assert!(
                            cond.field
                                .bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                        );
                        for v in &cond.values {
                            if let obop_registry::Lit::Text(t) = v {
                                assert!(index::where_value_ok(t), "{t:?} in {text}");
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(accepted + refused, 1000);
    assert!(
        refused > 500,
        "the fuzz must mostly refuse: {accepted} accepted, {refused} refused"
    );
    assert!(
        accepted > 0,
        "the fuzz must accept some, or it proves nothing"
    );
}
