//! What a database has to provide.
//!
//! To support another database, implement [`Driver`] and make `tests/contract.rs` pass against it.

use crate::{Row, Val};
use std::{borrow::Cow, future::Future, pin::Pin};

pub type Fut<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

pub trait Driver: Send + Sync {
    fn dialect(&self) -> Dialect;
    fn limits(&self) -> Limits;
    fn query<'a>(&'a self, sql: &'a str, args: &'a [Val]) -> Fut<'a, Vec<Row>>;
    /// Runs every statement in order as one unit. If any fails, or touches a different number of
    /// rows than it expects, none of them may take effect.
    ///
    /// A database without interactive transactions can still honour `expect`: after the statement,
    /// add one that fails when the last change count is wrong, such as inserting NULL into a
    /// NOT NULL column.
    fn batch<'a>(&'a self, stmts: &'a [Stmt]) -> Fut<'a, Vec<u64>>;
    /// Runs one statement that creates a table or index, and does nothing if it already exists.
    fn define<'a>(&'a self, sql: &'a str) -> Fut<'a, ()>;
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub values: usize,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub sql: Cow<'static, str>,
    pub args: Vec<Val>,
    pub expect: Option<u64>,
}

impl Stmt {
    pub fn new(sql: impl Into<Cow<'static, str>>, args: impl Into<Vec<Val>>) -> Self {
        Self { sql: sql.into(), args: args.into(), expect: None }
    }

    /// Undo the whole batch, with [`Error::Conflict`], unless exactly this many rows are touched.
    ///
    /// Only use this on an update that always changes something, such as one that raises a version
    /// number. MySQL can be set up to leave out rows that already held the new values.
    pub fn expect(mut self, rows: u64) -> Self {
        self.expect = Some(rows);
        self
    }
}

#[derive(Debug)]
pub enum Error {
    /// Something changed since it was read, so nothing was written.
    Conflict,
    /// A row with this key already exists, so nothing was written.
    Duplicate,
    /// The database can't be used as configured. Safe to show to an administrator.
    Setup(String),
    /// Anything else. For the log only: it can name tables and values.
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Conflict => f.write_str("changed by someone else in the meantime"),
            Error::Duplicate => f.write_str("already exists"),
            Error::Setup(m) | Error::Failed(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
    Mysql,
}

impl Dialect {
    /// Insert, or update every column that isn't part of the key when the row already exists.
    pub fn upsert(self, table: &str, keys: &[&str], columns: &[&str], rows: usize) -> String {
        let one = format!("({})", vec!["?"; columns.len()].join(", "));
        let values = vec![one; rows].join(", ");
        let changed: Vec<_> = columns.iter().filter(|c| !keys.contains(c)).collect();
        let mut sql = format!("INSERT INTO {table} ({}) VALUES {values}", columns.join(", "));
        if self == Dialect::Mysql {
            // Setting a key to itself is MySQL's way of saying "leave the row alone".
            let set: Vec<_> = if changed.is_empty() {
                vec![format!("{0} = {0}", keys[0])]
            } else {
                changed.iter().map(|c| format!("{c} = VALUES({c})")).collect()
            };
            sql += &format!(" ON DUPLICATE KEY UPDATE {}", set.join(", "));
        } else if changed.is_empty() {
            sql += &format!(" ON CONFLICT ({}) DO NOTHING", keys.join(", "));
        } else {
            let set: Vec<_> = changed.iter().map(|c| format!("{c} = excluded.{c}")).collect();
            sql += &format!(" ON CONFLICT ({}) DO UPDATE SET {}", keys.join(", "), set.join(", "));
        }
        sql
    }

    /// PostgreSQL numbers its placeholders; the others use `?` as written.
    pub(crate) fn placeholders(self, sql: &str) -> Cow<'_, str> {
        if self != Dialect::Postgres {
            return sql.into();
        }
        let mut out = String::with_capacity(sql.len() + 16);
        for (n, part) in sql.split('?').enumerate() {
            if n > 0 {
                out += &format!("${n}");
            }
            out += part;
        }
        out.into()
    }
}
