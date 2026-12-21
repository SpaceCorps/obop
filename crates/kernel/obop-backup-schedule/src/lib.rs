//! Backup scheduling, catalogue, off-host copies and retention.

use obop_backup::{backup, fsutil, modbackup};

pub mod catalog;
pub mod retention;
pub mod schedule;
pub mod sink;

#[cfg(test)]
use obop_ops_testkit as testkit;
