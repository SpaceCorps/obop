//! Joins and child aggregates of D105 (Decisions 6 to 9) against PostgreSQL: a read that names a
//! path `r1.r2.f` (a `LEFT JOIN` per reference, the target's row rule in its `ON`) or filters,
//! orders or groups on a total over children (a correlated subquery over the children the caller
//! may see) is sent twice, to the in-memory evaluator (the oracle, which follows the references
//! hop by hop under the caller's visibility) and to the database, and the answers must be equal
//! to the byte, for every principal, over the hostile data of the pushdown tests.
//!
//! The rig adds to the models of the pushdown tests a `lead_id` reference on the project (to the
//! first level of the chain, so `item.project_id.lead_id.up_id.label` is three references), a
//! `secret` field that an agent may not read, totals over children on the project and on the item
//! (some that lower and some that cannot: arithmetic around a total, a `where`), and a `link`
//! model that refers to an item (so `link.item_id.project_id.lead_id.label` is three references
//! too, and `link.item_id.dec`, `.at` and `.d` give a path to a decimal, an instant and a date).
//! Part of the references point at the wrong model, at nothing or at a record the caller may not
//! see, and a share of every field is missing or of the wrong type.
//!
//! Tests that need a server run when `OBOP_TEST_POSTGRES_URL` is set. The seed and the count are
//! `OBOP_JOIN_SEED` and `OBOP_JOIN_PER_PRINCIPAL`.

use super::*;
use obop_storage::pg_sql::mutants as sql_mutants;

const ZONES: [&str; 4] = [
    "UTC",
    "Europe/Stockholm",
    "America/Los_Angeles",
    "Pacific/Chatham",
];

/// The module of the pushdown tests with the additions above.
fn module_j(p: &str) -> Module {
    let n = |s: &str| format!("{p}_{s}");
    let mut m = module(p);
    let project = &mut m.models[0];
    project.fields.push(f("lead_id").reference(&n("c0")));
    project
        .fields
        .push(F::new("secret", "d", DataClass::Financial, false, U));
    let total =
        |name: &'static str, kind: FieldKind, src: String| f(name).kind(kind).computed(&src);
    let item = n("item");
    project.fields.extend([
        total("item_count", FieldKind::Number, format!("count({item})")),
        total("item_amt", FieldKind::Money, format!("sum({item}.amt)")),
        total("item_hi", FieldKind::Number, format!("max({item}.n)")),
        total("item_lo", FieldKind::Number, format!("min({item}.n)")),
        total("item_x2", FieldKind::Number, format!("count({item}) * 2")),
        total(
            "item_pos",
            FieldKind::Number,
            format!("count({item} where n > 0)"),
        ),
        // `where` forms that lower (Q197): a select and a number, `||`, `&&`, `!`, `is_set`, an
        // empty number read as 0 and a literal on the left.
        total(
            "item_open",
            FieldKind::Number,
            format!("count({item} where st == \"open\")"),
        ),
        total(
            "item_open_amt",
            FieldKind::Money,
            format!("sum({item}.amt where st == \"open\" || n < -3)"),
        ),
        total(
            "item_hi_set",
            FieldKind::Number,
            format!("max({item}.n where is_set(title) && !(n == 0) && 5 >= n)"),
        ),
        total(
            "item_lo_text",
            FieldKind::Number,
            format!("min({item}.n where title >= \"m\" && !is_set(body))"),
        ),
        // Children whose rule is the owner's alone: the item's rule also lets a visible project
        // show its items (`via`), so only these totals differ from reader to reader.
        total(
            "memo_count",
            FieldKind::Number,
            format!("count({})", n("memo")),
        ),
        total(
            "memo_sum",
            FieldKind::Number,
            format!("sum({}.weight)", n("memo")),
        ),
    ]);
    let link = n("link");
    let item_def = &mut m.models[1];
    item_def.fields.extend([
        total("link_count", FieldKind::Number, format!("count({link})")),
        total("link_sum", FieldKind::Money, format!("sum({link}.weight)")),
    ]);
    m.models.push(model(
        p,
        "memo",
        U,
        vec![
            f("project_id").reference(&n("project")),
            f("weight").kind(FieldKind::Number),
            f("owner"),
        ],
        Access {
            own: Some("owner"),
            ..Access::default()
        },
    ));
    m.models.push(model(
        p,
        "link",
        U,
        vec![
            f("item_id").reference(&item),
            f("weight").kind(FieldKind::Number),
            f("note"),
            f("owner"),
        ],
        Access {
            own: Some("owner"),
            via: Some("item_id"),
            ..Access::default()
        },
    ));
    m
}

/// The fields of a model of the rig of joins, with the kind of value each holds.
fn jfields(model: &str) -> Vec<(&'static str, K)> {
    let mut v: Vec<(&'static str, K)> = fields_of(model).to_vec();
    match model {
        "project" => v.extend([
            ("lead_id", K::LeadRef),
            ("secret", K::Text),
            ("item_count", K::Computed),
            ("item_amt", K::Computed),
            ("item_hi", K::Computed),
            ("item_lo", K::Computed),
            ("item_x2", K::Computed),
            ("item_pos", K::Computed),
            ("item_open", K::Computed),
            ("item_open_amt", K::Computed),
            ("item_hi_set", K::Computed),
            ("item_lo_text", K::Computed),
            ("memo_count", K::Computed),
            ("memo_sum", K::Computed),
        ]),
        "item" => v.extend([("link_count", K::Computed), ("link_sum", K::Computed)]),
        "link" => {
            v = vec![
                ("item_id", K::ItemRef),
                ("weight", K::Num),
                ("note", K::Text),
                ("owner", K::Person),
                ("id", K::Id),
            ]
        }
        _ => {}
    }
    v
}

/// The totals over children that the database computes (the others are finished in memory).
fn pushable(name: &str) -> bool {
    matches!(
        name,
        "item_count"
            | "item_amt"
            | "item_hi"
            | "item_lo"
            | "item_pos"
            | "item_open"
            | "item_open_amt"
            | "item_hi_set"
            | "item_lo_text"
            | "link_count"
            | "link_sum"
            | "memo_count"
            | "memo_sum"
    )
}

/// The model a reference field leads to.
fn target(model: &str, field: &str) -> Option<String> {
    match (model, field) {
        ("item", "project_id") => Some("project".into()),
        ("project", "lead_id") => Some("c0".into()),
        ("link", "item_id") => Some("item".into()),
        (m, "up_id") => {
            let level: usize = m.strip_prefix('c')?.parse().ok()?;
            (level + 1 < LEVELS).then(|| format!("c{}", level + 1))
        }
        _ => None,
    }
}

/// Every path of up to four references from `model`: the name, the kind of the last field, the
/// number of references, and whether the call is allowed (a computed last field and a fourth
/// reference are refused, on both paths alike).
fn paths_from(model: &str) -> Vec<(String, K, usize, bool)> {
    fn walk(model: &str, prefix: &str, depth: usize, out: &mut Vec<(String, K, usize, bool)>) {
        for (name, k) in jfields(model) {
            let full = format!("{prefix}{name}");
            if depth > 0 {
                out.push((full.clone(), k, depth, k != K::Computed && depth <= 3));
            }
            if depth < 4
                && let Some(t) = target(model, name)
            {
                walk(&t, &format!("{full}."), depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(model, "", 0, &mut out);
    out
}

/// How a generated call mixes plain fields, paths and totals over children.
#[derive(Clone, Copy)]
struct Style {
    /// Percent of the names that are paths.
    path: u64,
    /// Percent of the others that are totals over children, where the model has some.
    child: u64,
}

const MIXED: Style = Style {
    path: 55,
    child: 25,
};
const CHILDREN: Style = Style { path: 0, child: 80 };

/// One name for a filter, an order key, a group or a measure: the name, its kind, and whether
/// the database can answer it completely.
fn name_of(r: &mut Rng, model: &str, style: Style) -> (String, K, bool) {
    if r.chance(style.path) {
        let all = paths_from(model);
        if !all.is_empty() {
            // Mostly one to three references; a fourth now and then.
            let want = match r.below(100) {
                0..=44 => 1,
                45..=74 => 2,
                75..=94 => 3,
                _ => 4,
            };
            let some: Vec<_> = all.iter().filter(|p| p.2 == want).collect();
            if !some.is_empty() {
                let (n, k, _, ok) = r.pick(&some);
                return (n.clone(), *k, *ok);
            }
        }
    }
    let own = jfields(model);
    let totals: Vec<_> = own.iter().filter(|(_, k)| *k == K::Computed).collect();
    if !totals.is_empty() && r.chance(style.child) {
        let (n, k) = **r.pick(&totals);
        return (n.to_string(), k, pushable(n));
    }
    let (n, k) = *r.pick(&own);
    (n.to_string(), k, k != K::Computed || pushable(n))
}

/// A generated call over the rig of joins.
fn gen_join_query(r: &mut Rng, ids: &Ids, style: Style) -> Q {
    let model = *r.pick(&[
        "item", "item", "link", "link", "link", "project", "project", "c0", "c1", "c3",
    ]);
    let mut input = BTreeMap::new();
    let mut supported = true;
    let mut filter = Vec::new();
    for _ in 0..r.below(4) {
        let (n, k, ok) = name_of(r, model, style);
        let (c, cond_ok) = condition_for(r, &n, k, ids);
        // A computed total that lowers is one this package pushes down; a condition on a bucket
        // is not.
        let cond_ok = if k == K::Computed { ok } else { cond_ok && ok };
        supported &= cond_ok;
        filter.push(c);
    }
    if !filter.is_empty() {
        input.insert("filter".into(), Value::List(filter));
    }
    let lang = r.chance(25).then(|| *r.pick(&LANGS));
    if let Some((l, _)) = lang {
        input.insert("lang".into(), t(l));
    }
    if r.chance(35) {
        // An aggregate.
        let mut group_by: Vec<Value> = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for _ in 0..r.below(3) {
            let (n, k, ok) = name_of(r, model, style);
            if used.contains(&n) {
                continue;
            }
            if !matches!(
                k,
                K::Text
                    | K::Person
                    | K::Bool
                    | K::Sel
                    | K::Num
                    | K::Dec
                    | K::Date
                    | K::At
                    | K::ProjectRef
                    | K::ItemRef
                    | K::LeadRef
                    | K::Up
                    | K::Computed
            ) {
                continue;
            }
            supported &= ok;
            used.push(n.clone());
            group_by.push(match k {
                K::Date => obj(vec![
                    ("field", t(&n)),
                    (
                        "bucket",
                        t(r.pick(&["day", "week", "month", "quarter", "year"])),
                    ),
                ]),
                K::At => {
                    let mut v = vec![
                        ("field", t(&n)),
                        ("bucket", t(r.pick(&["day", "iso_week", "month", "year"]))),
                    ];
                    if r.chance(80) {
                        v.push(("zone", t(r.pick(&ZONES))));
                    }
                    obj(v)
                }
                _ => t(&n),
            });
        }
        let mut measures = Vec::new();
        let mut names: Vec<String> = Vec::new();
        if r.chance(60) {
            measures.push(obj(vec![("op", t("count"))]));
        }
        for _ in 0..r.below(4) {
            let (n, k, ok) = name_of(r, model, style);
            let ops: &[&str] = match k {
                K::Num | K::Dec | K::Computed => &["sum", "avg", "min", "max", "count"],
                K::Date | K::At | K::Text | K::Person | K::Sel => &["min", "max", "count"],
                K::Bool | K::ProjectRef | K::ItemRef | K::LeadRef | K::Up => &["count"],
                _ => continue,
            };
            let op = *r.pick(ops);
            let name = format!("{op}:{n}");
            if names.contains(&name) {
                continue;
            }
            names.push(name);
            supported &= ok;
            measures.push(obj(vec![("op", t(op)), ("field", t(&n))]));
        }
        if group_by.is_empty() && measures.is_empty() {
            measures.push(obj(vec![("op", t("count"))]));
        }
        input.insert(
            "aggregate".into(),
            obj(vec![
                ("group_by", Value::List(group_by)),
                ("measures", Value::List(measures)),
            ]),
        );
        return Q {
            model,
            cmd: "search",
            input,
            supported,
        };
    }
    let mut order = Vec::new();
    for _ in 0..r.below(3) {
        let (n, k, ok) = name_of(r, model, style);
        if k == K::Members {
            continue;
        }
        supported &= ok;
        if matches!(k, K::Text | K::Long | K::Person) && !lang.is_none_or(|(_, ok)| ok) {
            supported = false;
        }
        order.push(obj(vec![
            ("field", t(&n)),
            ("dir", t(if r.chance(50) { "asc" } else { "desc" })),
        ]));
    }
    if !order.is_empty() {
        input.insert("order".into(), Value::List(order));
    }
    if r.chance(70) {
        input.insert("limit".into(), Value::Int(1 + r.below(40) as i64));
    }
    if r.chance(30) {
        input.insert("offset".into(), Value::Int(1 + r.below(20) as i64));
    }
    Q {
        model,
        cmd: if r.chance(60) { "list" } else { "search" },
        input,
        supported,
    }
}

/// The rig of joins: the pushdown tests' data, a lead for every project, and the links.
fn pg_rig_j(seed: u64) -> Option<Rig> {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the join test is skipped");
        return None;
    };
    let store = Store::open(db.url()).unwrap();
    Some(new_rig_j(store, Some(db), seed, (60, 420, 50), 500))
}

fn new_rig_j(
    store: Store,
    db: Option<obop_storage::testing::TestDb>,
    seed: u64,
    sizes: (usize, usize, usize),
    links: usize,
) -> Rig {
    let p = format!("pd{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
    let d = Arc::new(Dispatcher::new());
    let m = module_j(&p);
    let v = obop_registry::check_module(&m);
    assert!(v.is_empty(), "{v:?}");
    d.register_crud(&m, &store);
    d.query_pushdown().set_strict(true);
    // The oracle of a path is the evaluator with the switch off (the gate is tested on its own).
    pushdown::force::PATHS.with(|c| c.set(true));
    // Decision 8 is on: the totals over children are the subject of these tests.
    d.query_pushdown().set_child_totals(true);
    d.query_pushdown().set_mode(Mode::Off);
    d.query_pushdown().set_text_rules(TextRules::Obop);
    d.query_pushdown()
        .set_candidate_cap(pushdown::DEFAULT_CANDIDATE_CAP);
    let mut ids = seed_data(&store, &p, seed, sizes, None);
    let mut r = Rng(seed ^ 0x51_4B);
    // The lead of a project is a record of the first level of the chain, now and then another
    // kind of record, a word or nothing, and sometimes missing.
    let mut ops = Vec::new();
    for pid in &ids.project {
        if let Some(v) = value(&mut r, K::LeadRef, &ids, &[]) {
            let mut patch = obop_storage::Fields::new();
            patch.insert("lead_id".into(), v);
            if r.chance(70) {
                patch.insert("secret".into(), J::String(word(&mut r)));
            }
            ops.push(Op::Merge {
                model: format!("{p}_project"),
                id: pid.clone(),
                patch,
            });
        }
    }
    for chunk in ops.chunks(200) {
        store.backend.apply(chunk).unwrap();
    }
    ids.link = (0..links).map(|i| format!("l{i:04}")).collect();
    let mut ops = Vec::new();
    for id in &ids.link {
        let mut fields = obop_storage::Fields::new();
        for (name, k) in [
            ("item_id", K::ItemRef),
            ("weight", K::Num),
            ("note", K::Text),
            ("owner", K::Person),
        ] {
            if let Some(v) = value(&mut r, k, &ids, &[]) {
                fields.insert(name.to_string(), v);
            }
        }
        ops.push(Op::Insert {
            model: format!("{p}_link"),
            id: id.clone(),
            fields,
        });
    }
    for chunk in ops.chunks(200) {
        store.backend.apply(chunk).unwrap();
    }
    // The memos of the projects: each belongs to one person, so each reader sees a different
    // share of a project's memos.
    let mut ops = Vec::new();
    for i in 0..400 {
        let mut fields = obop_storage::Fields::new();
        for (name, k) in [
            ("project_id", K::ProjectRef),
            ("weight", K::Num),
            ("owner", K::Person),
        ] {
            if let Some(v) = value(&mut r, k, &ids, &[]) {
                fields.insert(name.to_string(), v);
            }
        }
        ops.push(Op::Insert {
            model: format!("{p}_memo"),
            id: format!("m{i:04}"),
            fields,
        });
    }
    for chunk in ops.chunks(200) {
        store.backend.apply(chunk).unwrap();
    }
    Rig {
        d,
        p,
        ids,
        store,
        _db: db,
    }
}

/// One call of the pair the differential compares: the oracle and the database, under the
/// database's rules (`rules`, the forced oracle is the reference) or obop's own (the switch off
/// is the reference).
fn pair(
    rig: &Rig,
    who: &Principal,
    q: &Q,
    rules: Option<&CollName>,
) -> ((Answer, Option<Strategy>), (Answer, Option<Strategy>)) {
    match rules {
        Some(_) => (call_db(rig, who, q, true), call_db(rig, who, q, false)),
        None => (call(rig, who, q, Mode::Off), call(rig, who, q, Mode::On)),
    }
}

fn differs_pair(
    rig: &Rig,
    who: &Principal,
    q: &Q,
    rules: Option<&CollName>,
) -> Option<(Answer, Answer)> {
    let ((want, _), (got, _)) = pair(rig, who, q, rules);
    (want != got).then_some((want, got))
}

/// `per` generated calls for every principal. With `rules`, the database's text rules are in
/// force and aggregates are one statement; without, obop's own rules.
fn join_differential(
    rig: &Rig,
    rules: Option<&CollName>,
    seed: u64,
    per: usize,
    style: Style,
) -> Tally {
    rig.d.query_pushdown().set_text_rules(match rules {
        Some(c) => TextRules::Database(c.clone()),
        None => TextRules::Obop,
    });
    let mut tally = Tally::default();
    for (pi, (kind, who)) in principals().iter().enumerate() {
        let mut r = Rng(seed ^ ((pi as u64 + 1) * 0x9E37_79B9));
        for qi in 0..per {
            let q = gen_join_query(&mut r, &rig.ids, style);
            let ((want, ws), (got, strategy)) = pair(rig, who, &q, rules);
            tally.queries += 1;
            if rules.is_some() {
                assert!(
                    ws.is_none() || ws == Some(Strategy::Oracle),
                    "the forced call took {ws:?}"
                );
            }
            match strategy {
                Some(Strategy::Push) => tally.push += 1,
                Some(Strategy::Finish) => tally.finish += 1,
                _ => tally.oracle += 1,
            }
            let aggregate = q.input.contains_key("aggregate");
            // Aggregates are one statement only under the database's rules.
            if q.supported && want.is_ok() && (!aggregate || rules.is_some()) {
                tally.supported += 1;
                if strategy == Some(Strategy::Push) {
                    tally.supported_pushed += 1;
                }
            }
            match &want {
                Err(_) => tally.errors += 1,
                Ok(Value::List(l)) => tally.rows += l.len(),
                Ok(Value::Map(m)) => {
                    if let Some(Value::List(g)) = m.get("groups") {
                        tally.rows += g.len();
                    }
                    if let Some(Value::List(g)) = m.get("rows") {
                        tally.rows += g.len();
                    }
                }
                Ok(_) => {}
            }
            // The bytes a client reads, not only the value tree.
            let bytes = |a: &Answer| a.as_ref().ok().map(|v| v.to_json().to_string());
            if want == got && bytes(&want) != bytes(&got) && tally.failures.len() < 5 {
                tally.failures.push(format!(
                    "seed {seed}, principal {kind}, query {qi}: equal values, different JSON: {:?}",
                    q.input
                ));
            }
            if want != got && tally.failures.len() < 5 {
                let mut small = q.clone();
                'shrink: loop {
                    for s in smaller(&small) {
                        if differs_pair(rig, who, &s, rules).is_some() {
                            small = s;
                            continue 'shrink;
                        }
                    }
                    break;
                }
                let (w2, g2) =
                    differs_pair(rig, who, &small, rules).unwrap_or((want.clone(), got.clone()));
                tally.failures.push(format!(
                    "rules {rules:?}, seed {seed}, principal {kind}, query {qi}: {}.{} {:?}\n  shrunk to {}.{} {:?}\n  oracle: {}\n  pushed: {}",
                    q.model,
                    q.cmd,
                    q.input,
                    small.model,
                    small.cmd,
                    small.input,
                    short(&w2),
                    short(&g2)
                ));
            }
        }
    }
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
    tally
}

fn report(name: &str, rules: Option<&CollName>, seed: u64, per: usize, t: &Tally, secs: f64) {
    eprintln!(
        "{name}: rules {}, seed {seed}, {} queries ({per} per principal) in {secs:.1} s: push {}, finish {}, oracle {}; {} errors (equal on both paths), {} rows or groups compared; {} differences",
        rules.map_or("obop".to_string(), |c| c.to_string()),
        t.queries,
        t.push,
        t.finish,
        t.oracle,
        t.errors,
        t.rows,
        t.failures.len()
    );
}

#[test]
fn join_differential_on_postgresql() {
    // Paths in filters, orders, groups and measures: the statement with its joins, and the
    // evaluator that follows the references hop by hop, give one answer for every principal, under
    // obop's own text rules and under every collation the server has.
    let seed = env_num("OBOP_JOIN_SEED", 0x0D10_5008);
    let Some(rig) = pg_rig_j(seed) else { return };
    let per = env_num("OBOP_JOIN_PER_PRINCIPAL", 200) as usize;
    let colls = database_collations(&rig);
    assert!(
        colls.iter().any(|c| c.as_str() == "default") && colls.iter().any(|c| c.as_str() == "C"),
        "{colls:?}"
    );
    let mut failures = Vec::new();
    let (mut pushed, mut supported) = (0, 0);
    let rules: Vec<Option<&CollName>> = std::iter::once(None)
        .chain(colls.iter().map(Some))
        .collect();
    for rule in rules {
        let started = std::time::Instant::now();
        let t = join_differential(&rig, rule, seed, per, MIXED);
        report(
            "join_differential_on_postgresql",
            rule,
            seed,
            per,
            &t,
            started.elapsed().as_secs_f64(),
        );
        assert!(t.rows > 0, "{t:?}");
        pushed += t.supported_pushed;
        supported += t.supported;
        failures.extend(t.failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    // An all-fallback run must not pass: nearly every call that lowers is answered by one
    // statement.
    let share = pushed as f64 / supported.max(1) as f64;
    eprintln!(
        "join_differential_on_postgresql: {pushed} of {supported} supported calls pushed ({:.1} percent)",
        share * 100.0
    );
    assert!(supported > 400, "{supported}");
    assert!(share >= 0.95, "{pushed} of {supported}");
}

#[test]
fn child_aggregate_differential_on_postgresql() {
    // Totals over children as filters, orders and groups: the correlated subquery (with the
    // children's row rule) and the evaluator (which counts the children the caller may see) give
    // one answer, for every principal.
    let seed = env_num("OBOP_JOIN_SEED", 0x0D10_5009);
    let Some(rig) = pg_rig_j(seed) else { return };
    let per = env_num("OBOP_JOIN_PER_PRINCIPAL", 200) as usize;
    let colls = database_collations(&rig);
    let mut failures = Vec::new();
    let (mut pushed, mut supported) = (0, 0);
    let rules: Vec<Option<&CollName>> = std::iter::once(None)
        .chain(colls.iter().take(2).map(Some))
        .collect();
    for rule in rules {
        let started = std::time::Instant::now();
        let t = join_differential(&rig, rule, seed, per, CHILDREN);
        report(
            "child_aggregate_differential_on_postgresql",
            rule,
            seed,
            per,
            &t,
            started.elapsed().as_secs_f64(),
        );
        pushed += t.supported_pushed;
        supported += t.supported;
        failures.extend(t.failures);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    let share = pushed as f64 / supported.max(1) as f64;
    eprintln!(
        "child_aggregate_differential_on_postgresql: {pushed} of {supported} supported calls pushed ({:.1} percent)",
        share * 100.0
    );
    assert!(supported > 200, "{supported}");
    assert!(share >= 0.95, "{pushed} of {supported}");
}

/// Every deliberate mistake of a join or a child aggregate, switched on for the pushed call only,
/// is found by a difference from the evaluator.
#[test]
fn join_mutants_are_caught() {
    let seed = env_num("OBOP_JOIN_SEED", 0x0D10_500A);
    let Some(rig) = pg_rig_j(seed) else { return };
    let who = principals();
    let colls = database_collations(&rig);
    let coll = colls
        .iter()
        .find(|c| c.as_str() == "default")
        .cloned()
        .expect("the default collation");
    rig.d
        .query_pushdown()
        .set_text_rules(TextRules::Database(coll));
    let mut missed = Vec::new();
    let mut report = Vec::new();
    for m in Mutant::JOIN {
        let mut r = Rng(seed);
        let mut caught = None;
        for k in 0..4000 {
            let style = if k % 2 == 0 { MIXED } else { CHILDREN };
            let q = gen_join_query(&mut r, &rig.ids, style);
            let p = &who[k % who.len()].1;
            let (want, _) = call_db(&rig, p, &q, true);
            sql_mutants::set(Some(m));
            let (got, _) = call_db(&rig, p, &q, false);
            sql_mutants::set(None);
            if want != got {
                caught = Some(k);
                break;
            }
        }
        match caught {
            Some(k) => report.push(format!("{m:?} after {} queries", k + 1)),
            None => missed.push(format!("{m:?}")),
        }
    }
    rig.d.query_pushdown().set_text_rules(TextRules::Obop);
    eprintln!("join_mutants_are_caught: {}", report.join(", "));
    assert!(
        missed.is_empty(),
        "not caught within 4,000 queries: {missed:?}"
    );
}

// ---- hand-made data ----------------------------------------------------------------------

const GA: &str = "jt.acct";

/// Accounts (read group `jt.acct`, own rule), deals that refer to an account and have totals over
/// their lines, and lines (own rule). Every backend, one scenario.
fn hand_module(p: &str) -> Module {
    let n = |s: &str| format!("{p}_{s}");
    let acct = model(
        p,
        "acct",
        GA,
        vec![
            f("name"),
            f("owner"),
            f("region"),
            f("rev").kind(FieldKind::Number),
            F::new("salary", "d", DataClass::Financial, false, U),
        ],
        Access {
            own: Some("owner"),
            ..Access::default()
        },
    );
    let line = n("deal_line");
    let deal = model(
        p,
        "deal",
        U,
        vec![
            f("title"),
            f("owner"),
            f("open").kind(FieldKind::Bool),
            f("acct_id").reference(&n("acct")),
            F::new("hidden_acct", "d", DataClass::Financial, false, U).reference(&n("acct")),
            f("amount").kind(FieldKind::Money),
            f("lines_total")
                .kind(FieldKind::Number)
                .computed(&format!("sum({line}.qty)")),
            f("lines_n")
                .kind(FieldKind::Number)
                .computed(&format!("count({line})")),
            f("lines_double")
                .kind(FieldKind::Number)
                .computed(&format!("count({line}) * 2")),
            // Totals with a `where` that lowers (Q197).
            f("lines_big")
                .kind(FieldKind::Number)
                .computed(&format!("count({line} where qty >= 5)")),
            f("lines_bob")
                .kind(FieldKind::Number)
                .computed(&format!("sum({line}.qty where owner == \"bob\")")),
            f("lines_none")
                .kind(FieldKind::Number)
                .computed(&format!("sum({line}.qty where qty > 100)")),
        ],
        Access {
            own: Some("owner"),
            public_field: Some("open"),
            ..Access::default()
        },
    );
    let lines = model(
        p,
        "deal_line",
        U,
        vec![
            f("deal_id").reference(&n("deal")),
            f("qty").kind(FieldKind::Number),
            f("owner"),
        ],
        Access {
            own: Some("owner"),
            ..Access::default()
        },
    );
    Module {
        id: p.into(),
        name: "Joins".into(),
        models: vec![acct, deal, lines],
        ..Module::default()
    }
}

/// `m` with every model in the typed layout (D104): a table of its own, a text key, real columns
/// (`bigint` for the whole numbers, `boolean` for a flag, `text` for the rest, a reference
/// included, so that the hostile references of the scenario still fit). A join and a child total
/// then read tables, and the reference text meets a text key.
fn typed_hand_module(p: &str) -> Module {
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
    let mut m = hand_module(p);
    for def in m.models.iter_mut() {
        let fields: Vec<TypedField> = def
            .fields
            .iter()
            .filter(|f| f.computed.is_none())
            .map(|f| {
                let ty = match &f.kind {
                    FieldKind::Number | FieldKind::Money => PgType::BigInt,
                    FieldKind::Bool => PgType::Boolean,
                    _ => PgType::Text,
                };
                let mut tf = TypedField::new(f.name, ty);
                // The name of an account declares byte order, whatever the instance's rules say
                // (D104 Decision 5 (c)).
                if def.name.ends_with("_acct") && f.name == "name" {
                    tf.collation = Some("C".into());
                }
                tf
            })
            .collect();
        let spec = TypedSpec::new(def.name, IdType::Text, IdDefault::None, fields, vec![])
            .expect("a typed spec");
        def.ext.typed = Some(obop_registry::TypedDecl(Arc::new(spec)));
    }
    m
}

struct Hand {
    d: Arc<Dispatcher>,
    p: String,
    store: Store,
    backend: &'static str,
    _db: Option<obop_storage::testing::TestDb>,
    // Last on purpose: fields drop in the order they are declared, so the connections above are
    // closed before this file is removed. Windows will not remove an open file, and a `Drop for
    // Hand` that ran first left every one of these databases in the temp folder.
    _file: Option<TempDbFile>,
}

/// A SQLite file in the temp folder, removed together with its journal files when it is dropped.
struct TempDbFile(std::path::PathBuf);

impl Drop for TempDbFile {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut name = self.0.clone().into_os_string();
            name.push(suffix);
            let _ = std::fs::remove_file(name);
        }
    }
}

/// The backends the hand-made tests run on: memory, SQLite, and PostgreSQL when there is a
/// server, with the document layout and with every model typed (`pg-typed`).
fn hands() -> Vec<Hand> {
    let mut out = Vec::new();
    for backend in ["memory", "sqlite", "pg", "pg-typed"] {
        let (store, db, file) = match backend {
            "memory" => (Store::open("memory:").unwrap(), None, None),
            "sqlite" => {
                let path = std::env::temp_dir()
                    .join(format!("obop-join-{}.db", uuid::Uuid::now_v7().simple()));
                let url = format!("sqlite://{}", path.display().to_string().replace('\\', "/"));
                (Store::open(&url).unwrap(), None, Some(TempDbFile(path)))
            }
            _ => {
                let Some(db) = obop_storage::testing::TestDb::new() else {
                    continue;
                };
                (Store::open(db.url()).unwrap(), Some(db), None)
            }
        };
        let p = format!("jt{}", &uuid::Uuid::now_v7().simple().to_string()[24..]);
        let d = Arc::new(Dispatcher::new());
        let m = if backend == "pg-typed" {
            typed_hand_module(&p)
        } else {
            hand_module(&p)
        };
        let v = obop_registry::check_module(&m);
        assert!(v.is_empty(), "{v:?}");
        d.register_crud(&m, &store);
        d.query_pushdown().set_strict(true);
        pushdown::force::PATHS.with(|c| c.set(true));
        // Decision 8 is on: the totals over children are the subject of these tests.
        d.query_pushdown().set_child_totals(true);
        out.push(Hand {
            d,
            p,
            store,
            backend,
            _db: db,
            _file: file,
        });
    }
    out
}

fn principal(who: &str) -> Principal {
    match who {
        "ann" => Principal::user("ann", &[U, GA]),
        "bob" => Principal::user("bob", &[U, GA]),
        "carl" => Principal::user("carl", &[U]),
        "root" => Principal::user("root", &[U, GA, ADMIN_GROUP]),
        "agent" => Principal::agent("ann", &[U, GA], &[U, GA]),
        other => panic!("{other}"),
    }
}

/// How a call is made: the switch and the text rules.
#[derive(Clone, Copy, Debug)]
enum How {
    Off,
    /// The switch on, obop's own text rules.
    OnOwn,
    /// The switch on, the database's text rules in the collation `C`.
    OnC,
    /// The database's text rules in the collation `und-x-icu`: the oracle in memory, and the switch
    /// on.
    OffIcu,
    OnIcu,
}

impl Hand {
    fn insert(&self, model: &str, id: &str, fields: serde_json::Value) {
        let J::Object(m) = fields else { panic!() };
        self.store
            .backend
            .apply(&[Op::Insert {
                model: format!("{}_{model}", self.p),
                id: id.into(),
                fields: m,
            }])
            .unwrap();
    }

    fn go(
        &self,
        who: &str,
        model: &str,
        cmd: &str,
        input: Vec<(&str, Value)>,
        how: How,
    ) -> (Answer, Option<Strategy>) {
        let pd = self.d.query_pushdown();
        match how {
            How::Off => pd.set_mode(Mode::Off),
            How::OnOwn => {
                pd.set_mode(Mode::On);
                pd.set_text_rules(TextRules::Obop);
            }
            How::OnC => {
                pd.set_mode(Mode::On);
                pd.set_text_rules(TextRules::Database(CollName::new("C").unwrap()));
            }
            How::OffIcu | How::OnIcu => {
                pd.set_mode(Mode::On);
                pd.set_text_rules(TextRules::Database(CollName::new("und-x-icu").unwrap()));
                // The oracle follows the database's rules in memory, asking it for the order and
                // the matches of the strings.
                pushdown::force::ORACLE.with(|c| c.set(matches!(how, How::OffIcu)));
            }
        }
        pushdown::trace::LAST.with(|c| c.set(None));
        let out = self
            .d
            .call(
                Surface::Rest,
                &principal(who),
                &mut Vault::new(),
                &format!("{}_{model}.{cmd}", self.p),
                &obj(input),
            )
            .map(|r| r.value)
            .map_err(|e| format!("{e:?}"));
        pd.set_mode(Mode::Off);
        pushdown::force::ORACLE.with(|c| c.set(false));
        (out, pushdown::trace::LAST.with(|c| c.get()))
    }

    /// The hows this backend has: the database's own only when there is a database.
    fn hows(&self) -> Vec<How> {
        if self.backend.starts_with("pg") {
            vec![How::Off, How::OnOwn, How::OnC]
        } else {
            vec![How::Off, How::OnOwn]
        }
    }

    /// One call under every how, which must be one answer.
    fn all(&self, who: &str, model: &str, cmd: &str, input: Vec<(&str, Value)>) -> Answer {
        let mut first: Option<(How, Answer)> = None;
        for how in self.hows() {
            let (a, _) = self.go(who, model, cmd, input.clone(), how);
            match &first {
                None => first = Some((how, a)),
                Some((h0, a0)) => assert_eq!(
                    a0, &a,
                    "{}: {h0:?} and {how:?} differ for {who} {model}.{cmd} {input:?}",
                    self.backend
                ),
            }
        }
        first.unwrap().1
    }
}

fn filter(field: &str, op: &str, value: Value) -> Value {
    Value::List(vec![obj(vec![
        ("field", t(field)),
        ("op", t(op)),
        ("value", value),
    ])])
}

fn by(field: &str, dir: &str) -> Value {
    Value::List(vec![
        obj(vec![("field", t(field)), ("dir", t(dir))]),
        obj(vec![("field", t("id")), ("dir", t("asc"))]),
    ])
}

fn agg(group_by: Vec<Value>, measures: Vec<Value>) -> Value {
    obj(vec![
        ("group_by", Value::List(group_by)),
        ("measures", Value::List(measures)),
    ])
}

fn measure(op: &str, field: &str) -> Value {
    obj(vec![("op", t(op)), ("field", t(field))])
}

/// The key, the count and the first measure of each group.
fn groups_of(a: &Answer) -> Vec<(Value, i64, Value)> {
    let Ok(Value::Map(m)) = a else {
        panic!("{a:?}")
    };
    let Some(Value::List(g)) = m.get("groups") else {
        panic!("{a:?}")
    };
    g.iter()
        .map(|g| {
            let Value::Map(g) = g else { panic!() };
            let key = match g.get("key") {
                Some(Value::Map(k)) => k.values().next().cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            };
            let count = match g.get("count") {
                Some(Value::Int(n)) => *n,
                _ => -1,
            };
            let first = match g.get("measures") {
                Some(Value::Map(ms)) => ms.values().next().cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            };
            (key, count, first)
        })
        .collect()
}

fn seed_accounts(h: &Hand) {
    h.insert(
        "acct",
        "a1",
        serde_json::json!({"name": "Acme", "owner": "ann", "region": "north", "rev": 10}),
    );
    h.insert(
        "acct",
        "a2",
        serde_json::json!({"name": "Bolt", "owner": "bob", "region": "south", "rev": 100}),
    );
    h.insert(
        "acct",
        "a3",
        serde_json::json!({"name": "Core", "owner": "ann", "region": "north", "rev": 5}),
    );
    // d1 has a1, d2 a2 (which ann may not see), d3 an empty reference, d4 a dangling one, d5 a3,
    // d6 none at all, d7 a record of another model.
    for (id, acct, amount) in [
        ("d1", Some("a1"), 1),
        ("d2", Some("a2"), 2),
        ("d3", Some(""), 4),
        ("d4", Some("zzz"), 8),
        ("d5", Some("a3"), 16),
        ("d6", None, 32),
        ("d7", Some("d1"), 64),
    ] {
        let mut v = serde_json::json!({"title": id, "owner": "ann", "amount": amount});
        if let Some(a) = acct {
            v["acct_id"] = a.into();
        }
        h.insert("deal", id, v);
    }
}

#[test]
fn a_path_follows_the_collation_its_own_model_declares() {
    // D104 Decision 5 (c) reaches across a reference: the text at the end of a path has the
    // collation of the column of the model it is read on. Under the instance's rules `und-x-icu`
    // the names `acme`, `Bolt` and `core` order as `acme`, `Bolt`, `core`; an account table that
    // declares `C` orders them `Bolt`, `acme`, `core`, whichever model the search starts from.
    let mut seen = 0;
    for h in hands().into_iter().filter(|h| h.backend.starts_with("pg")) {
        for (id, name) in [("a1", "acme"), ("a2", "Bolt"), ("a3", "core")] {
            h.insert(
                "acct",
                id,
                serde_json::json!({"name": name, "owner": "ann", "region": "north", "rev": 1}),
            );
        }
        for (id, acct) in [("d1", "a1"), ("d2", "a2"), ("d3", "a3")] {
            h.insert(
                "deal",
                id,
                serde_json::json!({"title": id, "owner": "ann", "amount": 1, "acct_id": acct}),
            );
        }
        let input = || {
            vec![
                ("order", by("acct_id.name", "asc")),
                ("filter", filter("acct_id.name", "gt", t("a"))),
            ]
        };
        let (want, _) = h.go("ann", "deal", "search", input(), How::OffIcu);
        let (got, strategy) = h.go("ann", "deal", "search", input(), How::OnIcu);
        assert_eq!(strategy, Some(Strategy::Push), "{}: {got:?}", h.backend);
        assert_eq!(want, got, "{}", h.backend);
        // `a` < `acme`, and under `C` `Bolt` < `a`: so `Bolt` is not above `a` there.
        let typed = h.backend == "pg-typed";
        let expect: &[&str] = if typed {
            &["d1", "d3"]
        } else {
            &["d1", "d2", "d3"]
        };
        assert_eq!(ids_of(&got), expect, "{}", h.backend);
        let by_name = |h: &Hand| {
            let (a, s) = h.go(
                "ann",
                "deal",
                "search",
                vec![("order", by("acct_id.name", "asc"))],
                How::OnIcu,
            );
            assert_eq!(s, Some(Strategy::Push), "{}: {a:?}", h.backend);
            let (o, _) = h.go(
                "ann",
                "deal",
                "search",
                vec![("order", by("acct_id.name", "asc"))],
                How::OffIcu,
            );
            assert_eq!(a, o, "{}", h.backend);
            ids_of(&a)
        };
        let order = by_name(&h);
        let expect: &[&str] = if typed {
            &["d2", "d1", "d3"]
        } else {
            &["d1", "d2", "d3"]
        };
        assert_eq!(order, expect, "{}", h.backend);
        seen += 1;
    }
    if seen == 0 {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the path collation test is skipped");
    }
}

#[test]
fn path_to_a_hidden_record_is_empty_and_keeps_the_row() {
    // The caller reads the account of a deal through its reference. An account that the caller may
    // not see is as good as none: its fields are empty and the deal stays, in every filter, order
    // and group, and in every count and sum. The hidden record contributes nothing.
    for h in hands() {
        seed_accounts(&h);
        let ids = |a: Answer| ids_of(&a);
        // A filter on the region.
        let north = h.all(
            "ann",
            "deal",
            "search",
            vec![
                ("filter", filter("acct_id.region", "eq", t("north"))),
                ("order", by("id", "asc")),
            ],
        );
        assert_eq!(ids(north), ["d1", "d5"], "{}", h.backend);
        // Not north, and empty, are the deals whose account is hidden, missing, dangling or of
        // another model: five rows, none dropped.
        for (op, v) in [("is_null", Value::Bool(true)), ("ne", t("north"))] {
            let a = h.all(
                "ann",
                "deal",
                "search",
                vec![
                    ("filter", filter("acct_id.region", op, v)),
                    ("order", by("id", "asc")),
                ],
            );
            assert_eq!(ids(a), ["d2", "d3", "d4", "d6", "d7"], "{} {op}", h.backend);
        }
        // The same caller with the administrator's eyes sees the south.
        let south = h.all(
            "root",
            "deal",
            "search",
            vec![("filter", filter("acct_id.region", "eq", t("south")))],
        );
        assert_eq!(ids(south), ["d2"], "{}", h.backend);
        // The order puts the empty last and keeps every row.
        let sorted = h.all(
            "ann",
            "deal",
            "search",
            vec![("order", by("acct_id.region", "asc"))],
        );
        assert_eq!(
            ids(sorted.clone()),
            ["d1", "d5", "d2", "d3", "d4", "d6", "d7"],
            "{}",
            h.backend
        );
        assert_eq!(total_of(&sorted), Some(7));
        // The count of a group and its sum: seven deals, two accounts, the hidden one left out.
        let grouped = |who: &str| {
            h.all(
                who,
                "deal",
                "search",
                vec![(
                    "aggregate",
                    agg(
                        vec![t("acct_id.region")],
                        vec![measure("max", "acct_id.rev")],
                    ),
                )],
            )
        };
        let ann = grouped("ann");
        assert_eq!(total_of(&ann), Some(7), "{}", h.backend);
        assert_eq!(
            groups_of(&ann),
            [
                (t("north"), 2, Value::Int(10)),
                (Value::Null, 5, Value::Null)
            ],
            "{}",
            h.backend
        );
        let root = grouped("root");
        assert_eq!(total_of(&root), Some(7));
        assert_eq!(
            groups_of(&root),
            [
                (t("north"), 2, Value::Int(10)),
                (t("south"), 1, Value::Int(100)),
                (Value::Null, 4, Value::Null)
            ],
            "{}",
            h.backend
        );
        // A path is never in a row that is shown.
        let page = h.all(
            "ann",
            "deal",
            "list",
            vec![
                ("filter", filter("acct_id.region", "eq", t("north"))),
                ("order", by("acct_id.region", "desc")),
            ],
        );
        let Ok(Value::List(rows)) = &page else {
            panic!("{page:?}")
        };
        assert!(
            rows.iter().all(|r| match r {
                Value::Map(m) => m.keys().all(|k| !k.contains('.')),
                _ => false,
            }),
            "{rows:?}"
        );
    }
}

/// The `next` of a page, when there is one.
fn next_of(a: &Answer) -> Option<String> {
    match a {
        Ok(Value::Map(m)) => match m.get("next") {
            Some(Value::Text(c)) => Some(c.clone()),
            _ => None,
        },
        _ => None,
    }
}

#[test]
fn a_page_ordered_by_a_path_continues_from_its_cursor() {
    // D78's cursor holds the order keys of the last row of a page. A key that is a path is not in
    // the row that is shown, so the cursor reads it again; the next page must start where the
    // last one ended, on every backend, in the evaluator and in the statement of arms.
    for h in hands() {
        seed_accounts(&h);
        for who in ["ann", "root"] {
            for dir in ["asc", "desc"] {
                for how in h.hows() {
                    let whole = ids_of(
                        &h.go(
                            who,
                            "deal",
                            "search",
                            vec![("order", by("acct_id.region", dir))],
                            how,
                        )
                        .0,
                    );
                    assert_eq!(whole.len(), 7, "{} {who} {dir} {how:?}", h.backend);
                    for limit in [1, 2, 3] {
                        let mut got = Vec::new();
                        let mut after: Option<String> = None;
                        for _ in 0..20 {
                            let mut input = vec![
                                ("order", by("acct_id.region", dir)),
                                ("limit", Value::Int(limit)),
                            ];
                            if let Some(c) = &after {
                                input.push(("after", Value::Text(c.clone())));
                            }
                            let (page, _) = h.go(who, "deal", "search", input, how);
                            assert!(page.is_ok(), "{page:?}");
                            got.extend(ids_of(&page));
                            match next_of(&page) {
                                Some(c) => after = Some(c),
                                None => break,
                            }
                        }
                        assert_eq!(
                            got, whole,
                            "{} {who} {dir} {how:?} limit {limit}: the pages are not the whole",
                            h.backend
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_path_is_a_field_that_does_not_exist_unless_the_pushdown_is_on() {
    // Q199, as built: paths answer only while `OBOP_QUERY_PUSHDOWN` is `on`. With the switch off
    // or in `shadow` (which measures and widens nothing) a path is unknown, as on an older
    // server, in a filter, an order, a group key and a measure, for `list` and for `search`.
    for h in hands() {
        seed_accounts(&h);
        // The gate itself is under test: the rigs of the differentials turn it off.
        pushdown::force::PATHS.with(|c| c.set(false));
        let name = "acct_id.region";
        let want = format!("unknown field {}_deal.{name}", h.p);
        let inputs: Vec<(&str, Vec<(&str, Value)>)> = vec![
            ("search", vec![("filter", filter(name, "eq", t("north")))]),
            ("search", vec![("order", by(name, "asc"))]),
            ("list", vec![("order", by(name, "asc"))]),
            ("search", vec![("aggregate", agg(vec![t(name)], vec![]))]),
            (
                "search",
                vec![("aggregate", agg(vec![], vec![measure("count", name)]))],
            ),
        ];
        let call = |mode: Mode, cmd: &str, input: Vec<(&str, Value)>| {
            h.d.query_pushdown().set_mode(mode);
            let out =
                h.d.call(
                    Surface::Rest,
                    &principal("ann"),
                    &mut Vault::new(),
                    &format!("{}_deal.{cmd}", h.p),
                    &obj(input),
                )
                .map(|r| r.value)
                .map_err(|e| format!("{e:?}"));
            h.d.query_pushdown().set_mode(Mode::Off);
            out
        };
        for (cmd, input) in inputs {
            for mode in [Mode::Off, Mode::Shadow] {
                let e = call(mode, cmd, input.clone()).unwrap_err();
                assert!(
                    e.contains(&want),
                    "{} {mode:?} {cmd} {input:?}: {e}",
                    h.backend
                );
            }
            let on = call(Mode::On, cmd, input.clone());
            assert!(on.is_ok(), "{} on {cmd} {input:?}: {on:?}", h.backend);
        }
        // A name without a dot is not touched by the gate.
        assert!(
            call(
                Mode::Off,
                "search",
                vec![("filter", filter("title", "eq", t("d1")))]
            )
            .is_ok()
        );
    }
}

#[test]
fn path_through_an_unreadable_field_is_unknown_field() {
    // A path is allowed only when the caller may list every model on it and read every reference
    // and the last field in clear. Otherwise it is a field that does not exist: the same error as
    // for a name that is not there, so that it is no oracle for what is behind it (D10).
    for h in hands() {
        seed_accounts(&h);
        let deal = format!("{}_deal", h.p);
        let want = |name: &str| format!("unknown field {deal}.{name}");
        let cases: Vec<(&str, &str)> = vec![
            // An agent may not read `salary` (financial data), nor follow `hidden_acct`.
            ("agent", "acct_id.salary"),
            ("agent", "hidden_acct.region"),
            // Carl holds no group of the account model: he may not list it.
            ("carl", "acct_id.region"),
            ("carl", "acct_id.id"),
            // Not there at all.
            ("ann", "acct_id.nosuch"),
            ("ann", "nosuch.region"),
            ("ann", "title.region"),
            ("ann", "acct_id."),
            ("ann", ".region"),
            ("ann", "acct_id..region"),
        ];
        for (who, name) in cases {
            // The name in a filter, an order, a group and a measure.
            let inputs: Vec<Vec<(&str, Value)>> = vec![
                vec![("filter", filter(name, "is_null", Value::Bool(true)))],
                vec![("order", by(name, "asc"))],
                vec![("aggregate", agg(vec![t(name)], vec![]))],
                vec![("aggregate", agg(vec![], vec![measure("max", name)]))],
            ];
            for input in inputs {
                for how in h.hows() {
                    let (a, _) = h.go(who, "deal", "search", input.clone(), how);
                    let e = a.unwrap_err();
                    assert!(
                        e.contains(&want(name)),
                        "{} {how:?} {who} {name}: {e}",
                        h.backend
                    );
                }
            }
        }
        // A computed field is not the last field of a path (D105 Decision 6).
        let (a, _) = h.go(
            "ann",
            "deal_line",
            "search",
            vec![("filter", filter("deal_id.lines_total", "gt", Value::Int(0)))],
            How::Off,
        );
        let e = a.unwrap_err();
        assert!(e.contains("computed field"), "{e}");
    }
}

fn seed_lines(h: &Hand) {
    for (id, owner) in [("e1", "ann"), ("e2", "bob"), ("e3", "ann")] {
        h.insert(
            "deal",
            id,
            serde_json::json!({"title": id, "owner": owner, "open": true, "amount": 1}),
        );
    }
    for (id, deal, qty, owner) in [
        ("l1", "e1", 2, "ann"),
        ("l2", "e1", 5, "bob"),
        ("l3", "e1", 7, "ann"),
        ("l4", "e2", 1, "bob"),
    ] {
        h.insert(
            "deal_line",
            id,
            serde_json::json!({"deal_id": deal, "qty": qty, "owner": owner}),
        );
    }
}

fn field_of(a: &Answer, id: &str, field: &str) -> Value {
    let rows = match a {
        Ok(Value::List(l)) => l.clone(),
        Ok(Value::Map(m)) => match m.get("rows") {
            Some(Value::List(l)) => l.clone(),
            _ => vec![],
        },
        other => panic!("{other:?}"),
    };
    for r in rows {
        if let Value::Map(m) = &r
            && m.get("id") == Some(&t(id))
        {
            return m.get(field).cloned().unwrap_or(Value::Null);
        }
    }
    panic!("{id} is not in {a:?}")
}

#[test]
fn child_total_counts_only_visible_children() {
    // D105 Decision 8, on every backend: a total over children that a read computes counts the
    // children the caller may see. Two callers see two totals of one record; an administrator
    // sees every child.
    for h in hands() {
        seed_lines(&h);
        for (who, total, n) in [("ann", 9, 2), ("bob", 5, 1), ("root", 14, 3)] {
            // `list` and `search` show the total the caller sees.
            for cmd in ["list", "search"] {
                let a = h.all(who, "deal", cmd, vec![("order", by("id", "asc"))]);
                assert_eq!(
                    field_of(&a, "e1", "lines_total"),
                    Value::Int(total),
                    "{} {who} {cmd}",
                    h.backend
                );
                assert_eq!(
                    field_of(&a, "e1", "lines_n"),
                    Value::Int(n),
                    "{} {who} {cmd}",
                    h.backend
                );
            }
            // `get` too.
            let g = h.all(who, "deal", "get", vec![("id", t("e1"))]);
            let Ok(Value::Map(m)) = &g else {
                panic!("{g:?}")
            };
            assert_eq!(
                m.get("lines_total"),
                Some(&Value::Int(total)),
                "{} {who} get",
                h.backend
            );
        }
        // A deal with no line the caller sees has an empty sum (Q195, the owner's ruling of
        // 2026-12-02: PostgreSQL's `sum` of no row is `NULL`) and the count 0.
        let a = h.all("ann", "deal", "search", vec![("order", by("id", "asc"))]);
        assert_eq!(
            field_of(&a, "e2", "lines_total"),
            Value::Null,
            "{}",
            h.backend
        );
        assert_eq!(field_of(&a, "e3", "lines_n"), Value::Int(0));
        // A filter, an order and a group on the total follow the same visibility.
        for (who, min, want) in [
            ("ann", 9, vec!["e1"]),
            ("ann", 10, vec![]),
            ("bob", 5, vec!["e1"]),
            ("bob", 6, vec![]),
            ("root", 14, vec!["e1"]),
        ] {
            let a = h.all(
                who,
                "deal",
                "search",
                vec![("filter", filter("lines_total", "gte", Value::Int(min)))],
            );
            assert_eq!(ids_of(&a), want, "{} {who} {min}", h.backend);
        }
        let by_total = h.all(
            "bob",
            "deal",
            "search",
            vec![("order", by("lines_total", "asc"))],
        );
        // Bob sees no line of `e3`, so its total is empty, and empty values come last in an
        // ascending order under every rule (a descending order puts them first under the
        // database's rules and last under obop's, D76 Decision 5, which this test does not mix).
        assert_eq!(ids_of(&by_total), ["e2", "e1", "e3"], "{}", h.backend);
        let grouped = h.all(
            "ann",
            "deal",
            "search",
            vec![("aggregate", agg(vec![t("lines_n")], vec![]))],
        );
        assert_eq!(
            groups_of(&grouped)
                .iter()
                .map(|g| (g.0.clone(), g.1))
                .collect::<Vec<_>>(),
            [(Value::Int(0), 2), (Value::Int(2), 1)],
            "{}",
            h.backend
        );
    }
}

#[test]
fn a_where_that_lowers_is_one_subquery_and_a_sum_of_none_is_empty() {
    // Q197 and Q195 (the owner's ruling of 2026-12-02): a total with a `where` of comparisons,
    // `&&`, `||`, `!` and `is_set` is a subquery under the children's row rule; a `sum` of no
    // child is empty, with or without a `where`, on every backend.
    for h in hands() {
        seed_lines(&h);
        for (who, big, bob_sum) in [
            ("ann", Value::Int(1), Value::Null),
            ("bob", Value::Int(1), Value::Int(5)),
            ("root", Value::Int(2), Value::Int(5)),
        ] {
            for cmd in ["list", "search"] {
                let a = h.all(who, "deal", cmd, vec![("order", by("id", "asc"))]);
                for (field, want) in [("lines_big", &big), ("lines_bob", &bob_sum)] {
                    assert_eq!(
                        &field_of(&a, "e1", field),
                        want,
                        "{} {who} {cmd} {field}",
                        h.backend
                    );
                }
                assert_eq!(field_of(&a, "e1", "lines_none"), Value::Null);
                assert_eq!(field_of(&a, "e3", "lines_big"), Value::Int(0));
            }
        }
        // A filter, an order and a group on them, under every how, are one answer.
        for (field, op, v) in [
            ("lines_big", "gte", Value::Int(1)),
            ("lines_bob", "eq", Value::Int(5)),
            ("lines_none", "is_null", Value::Bool(true)),
            ("lines_total", "is_null", Value::Bool(true)),
        ] {
            for who in ["ann", "bob", "root", "carl"] {
                // `all` asserts that every how gives one answer.
                let _ = h.all(
                    who,
                    "deal",
                    "search",
                    vec![
                        ("filter", filter(field, op, v.clone())),
                        ("order", by(field, "desc")),
                    ],
                );
            }
        }
        let a = h.all(
            "ann",
            "deal",
            "search",
            vec![
                (
                    "filter",
                    filter("lines_total", "is_null", Value::Bool(true)),
                ),
                ("order", by("id", "asc")),
            ],
        );
        assert_eq!(ids_of(&a), ["e2", "e3"], "{}", h.backend);
        let _ = h.all(
            "root",
            "deal",
            "search",
            vec![(
                "aggregate",
                agg(vec![t("lines_big")], vec![measure("sum", "lines_bob")]),
            )],
        );
        if h.backend.starts_with("pg") {
            for field in ["lines_big", "lines_bob", "lines_none"] {
                let (a, s) = h.go(
                    "ann",
                    "deal",
                    "search",
                    vec![("filter", filter(field, "is_null", Value::Bool(false)))],
                    How::OnC,
                );
                assert_eq!(s, Some(Strategy::Push), "{field}: {a:?}");
            }
        }
    }
}

#[test]
fn child_totals_are_unchanged_while_the_switch_is_off() {
    // OR-46: with `OBOP_CHILD_TOTALS_IN_DATABASE` off, a total counts every child whoever reads,
    // a sum of no child is 0, and a filter on a total is not pushed.
    for h in hands() {
        h.d.query_pushdown().set_child_totals(false);
        seed_lines(&h);
        for who in ["ann", "bob", "root"] {
            let a = h.all(who, "deal", "search", vec![("order", by("id", "asc"))]);
            assert_eq!(field_of(&a, "e1", "lines_total"), Value::Int(14), "{who}");
            assert_eq!(field_of(&a, "e1", "lines_n"), Value::Int(3), "{who}");
            assert_eq!(field_of(&a, "e3", "lines_total"), Value::Int(0), "{who}");
            assert_eq!(field_of(&a, "e1", "lines_big"), Value::Int(2), "{who}");
            assert_eq!(field_of(&a, "e1", "lines_bob"), Value::Int(5), "{who}");
            assert_eq!(field_of(&a, "e3", "lines_none"), Value::Int(0), "{who}");
        }
        if h.backend.starts_with("pg") {
            let (a, s) = h.go(
                "ann",
                "deal",
                "search",
                vec![("filter", filter("lines_total", "gte", Value::Int(14)))],
                How::OnC,
            );
            assert_eq!(s, Some(Strategy::Finish), "{a:?}");
            assert_eq!(ids_of(&a), ["e1"]);
        }
    }
}

#[test]
fn expression_around_aggregates_is_finish() {
    // A total with arithmetic around the aggregate keeps the expression language's semantics, so
    // a filter or an order on it is finished in memory over the children the caller may see; a
    // bare total is one subquery.
    for h in hands().into_iter().filter(|h| h.backend.starts_with("pg")) {
        seed_lines(&h);
        let (bare, s) = h.go(
            "ann",
            "deal",
            "search",
            vec![("filter", filter("lines_total", "gt", Value::Int(0)))],
            How::OnC,
        );
        assert_eq!(s, Some(Strategy::Push), "{bare:?}");
        assert_eq!(ids_of(&bare), ["e1"]);
        let input = || {
            vec![
                ("filter", filter("lines_double", "gt", Value::Int(3))),
                ("order", by("lines_double", "desc")),
            ]
        };
        let (wrapped, s) = h.go("ann", "deal", "search", input(), How::OnC);
        assert_eq!(s, Some(Strategy::Finish), "{wrapped:?}");
        let (want, _) = h.go("ann", "deal", "search", input(), How::Off);
        assert_eq!(wrapped, want);
        assert_eq!(ids_of(&wrapped), ["e1"]);
        assert_eq!(
            field_of(&wrapped, "e1", "lines_double"),
            Value::Int(4),
            "twice the two lines ann sees"
        );
    }
}

#[test]
fn three_hops_allowed_and_a_fourth_refused() {
    let Some(rig) = pg_rig_j(0x0D10_500B) else {
        return;
    };
    let who = &principals()[0].1;
    let one = |name: &str, model: &'static str| {
        let mut input = BTreeMap::new();
        input.insert("filter".into(), filter(name, "is_null", Value::Bool(false)));
        input.insert("limit".into(), Value::Int(5));
        Q {
            model,
            cmd: "search",
            input,
            supported: true,
        }
    };
    for (model, name, ok) in [
        ("link", "item_id.title", true),
        ("link", "item_id.project_id.name", true),
        ("link", "item_id.project_id.lead_id.label", true),
        ("link", "item_id.project_id.lead_id.up_id.label", false),
        ("c0", "up_id.label", true),
        ("c0", "up_id.up_id.label", true),
        ("c0", "up_id.up_id.up_id.label", true),
        ("c0", "up_id.up_id.up_id.up_id.label", false),
    ] {
        let q = one(name, model);
        for mode in [Mode::Off, Mode::On] {
            let (a, _) = call(&rig, who, &q, mode);
            match (&a, ok) {
                (Ok(_), true) => {}
                (Err(e), false) => {
                    assert!(e.contains("at most 3 references"), "{name}: {e}");
                }
                _ => panic!("{name} {mode:?}: {a:?}"),
            }
        }
    }
}
