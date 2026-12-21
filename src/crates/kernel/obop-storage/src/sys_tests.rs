//! System field tests that need a transaction view or the clock of the driver.

use super::*;
use crate::changes::{erase, ins};
use crate::sysfields::parse_micros;
use serde_json::json;

// ---- a store that cannot keep history -----------------------------------------------------------

#[test]
fn a_store_without_a_history_refuses_a_model_that_wants_one_and_stamps_one_that_does_not() {
    // The four methods every transaction must have and none of the others: what the transaction
    // of a backend that has not learnt about history looks like to the planner.
    #[derive(Default)]
    struct Bare {
        rows: BTreeMap<(String, String), Fields>,
    }
    impl crate::atomic::TxView for Bare {
        fn tx_get(&mut self, model: &str, id: &str) -> Result<Option<Fields>> {
            Ok(self.rows.get(&(model.into(), id.into())).cloned())
        }
        fn tx_insert(&mut self, model: &str, id: &str, fields: &Fields) -> Result<()> {
            self.rows.insert((model.into(), id.into()), fields.clone());
            Ok(())
        }
        fn tx_put(&mut self, model: &str, id: &str, fields: &Fields) -> Result<()> {
            self.tx_insert(model, id, fields)
        }
        fn tx_delete(&mut self, model: &str, id: &str) -> Result<()> {
            self.rows.remove(&(model.into(), id.into()));
            Ok(())
        }
    }
    let tracking = Tracking::new();
    tracking.set(
        "log",
        Track {
            history: true,
            ..Track::default()
        },
    );
    tracking.set("quiet", Track::default());
    let ctx = WriteCtx::new("ann", "rest", "x");
    let mut tx = Bare::default();
    // Stamping needs nothing but the clock of the process.
    crate::atomic::run_ops(
        &mut tx,
        &[ins("quiet", "q", json!({"a": 1}))],
        &ctx,
        &tracking,
    )
    .unwrap();
    assert_eq!(tx.rows[&("quiet".into(), "q".into())]["row_version"], 1);
    // History cannot be written: the batch is refused instead of losing the entries.
    let r = crate::atomic::run_ops(
        &mut tx,
        &[ins("log", "l", json!({"a": 1}))],
        &ctx,
        &tracking,
    );
    assert_eq!(
        r,
        Err(ApplyError::Storage(
            "this storage backend keeps no change history".into()
        ))
    );
    let r = crate::atomic::run_ops(&mut tx, &[erase("log", "l")], &ctx, &tracking);
    assert!(matches!(r, Err(ApplyError::Storage(_))), "{r:?}");
}

#[test]
fn the_postgres_clock_is_the_database_clock() {
    // Without a test clock PostgreSQL stamps with `clock_timestamp()` after the row lock, and
    // `clock_micros` answers `transaction_timestamp()`: the same server clock, in microseconds.
    let Some(db) = crate::testing::TestDb::new() else {
        eprintln!(
            "SKIPPED (not run): OBOP_TEST_POSTGRES_URL is not set, so the database clock of \
             PostgreSQL was not read"
        );
        return;
    };
    let cfg = crate::pgpool::PgPoolConfig {
        size: 3,
        ..crate::pgpool::PgPoolConfig::one_shot()
    };
    let pg = crate::pg::Pg::connect_with(db.url(), cfg).expect("a PostgreSQL store");
    let b = Tracked::new(Arc::new(pg));
    b.track(
        "deal",
        Track {
            history: false,
            ..Track::default()
        },
    );
    let write = |op: Op| {
        b.apply_ctx(&WriteCtx::new("ann", "rest", "deal.update"), &[op])
            .unwrap()
    };
    let at = |id: &str| {
        let r = b.get("deal", id).unwrap().expect("the record");
        parse_micros(r["updated_at"].as_str().unwrap()).unwrap()
    };
    write(ins("deal", "d1", json!({"n": 1})));
    let w = b.clock_micros().unwrap();
    write(ins("deal", "d2", json!({"n": 2})));
    let (s1, s2) = (at("d1"), at("d2"));
    assert!(s1 < w && w < s2, "{s1} < {w} < {s2}");
    // An instant of this era in microseconds (the server runs on this machine's clock in the
    // tests, so a day is a loose bound that only catches a wrong unit).
    let host = sysfields::host_micros();
    assert!((w - host).abs() < 86_400_000_000, "{w} vs {host}");
    drop(b);
    drop(db);
}
