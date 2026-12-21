//! D108, T4: when the backup pool may be opened beside the build. The record store's pool must
//! have a second connection and may queue a caller for it; with one connection, or with
//! `OBOP_DB_MAX_WAITERS=0` (a call that finds no free connection is refused at once), the start
//! keeps the old order.

use super::pools_may_open_beside;
use obop_storage::PgPoolConfig;

fn cfg(vars: &[(&str, &str)]) -> PgPoolConfig {
    PgPoolConfig::from_lookup(&|k| {
        vars.iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    })
    .unwrap()
}

#[test]
fn the_default_pool_opens_the_backup_pool_beside_the_build() {
    assert!(pools_may_open_beside(&cfg(&[])));
}

#[test]
fn a_pool_of_one_connection_keeps_the_old_order() {
    assert!(!pools_may_open_beside(&cfg(&[("OBOP_DB_POOL_SIZE", "1")])));
}

#[test]
fn a_pool_of_two_connections_opens_beside() {
    assert!(pools_may_open_beside(&cfg(&[("OBOP_DB_POOL_SIZE", "2")])));
}

#[test]
fn a_pool_that_never_queues_a_caller_keeps_the_old_order_at_any_size() {
    for size in ["2", "8", "64"] {
        assert!(
            !pools_may_open_beside(&cfg(&[
                ("OBOP_DB_POOL_SIZE", size),
                ("OBOP_DB_MAX_WAITERS", "0"),
            ])),
            "size {size}, no waiters"
        );
    }
    assert!(pools_may_open_beside(&cfg(&[
        ("OBOP_DB_POOL_SIZE", "2"),
        ("OBOP_DB_MAX_WAITERS", "1"),
    ])));
}
