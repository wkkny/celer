//! Disk persistence: paths under Application Support and the SQLite store.

use chrono::Local;

pub mod paths;
pub mod sqlite;

pub fn now() -> i64 {
    Local::now().timestamp()
}
