//! The database layer.
//!
//! The rest of the app sees [`Db`]: it reads with [`Db::rows`] and writes with [`Db::batch`].
//! What is underneath is a [`Driver`], and nothing outside this crate knows which one is in use.
//!
//! **The only write is a batch that applies completely or not at all.** Some hosted databases
//! offer nothing more, so there is deliberately no way to hold a transaction open across reads.
//! Code that would read, decide and then write instead puts the decision in the statement
//! (`WHERE version = ?`) and says how many rows it expects with [`Stmt::expect`].
//!
//! **SQL is written in the subset every engine shares**, with `?` for values. The few places
//! where engines differ are covered by [`Dialect`]. Values are always bound, never formatted in.

mod driver;
mod remote;
pub mod schema;
mod sqlite;
mod value;

pub use driver::{Dialect, Driver, Error, Fut, Limits, Stmt};
pub use value::{Row, Val};

use std::sync::Arc;

#[derive(Clone)]
pub struct Db {
    driver: Arc<dyn Driver>,
}

impl Db {
    /// Connects to `sqlite:<path>`, `postgres://…`, `mysql://…` or `mariadb://…`.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        let driver: Arc<dyn Driver> = match url.split_once(':') {
            Some(("sqlite", path)) => Arc::new(sqlite::Sqlite::open(path).await?),
            Some(("postgres" | "postgresql" | "mysql" | "mariadb", _)) => Arc::new(remote::Remote::connect(url).await?),
            _ => return Err(Error::Setup("The database address must start with sqlite:, postgres://, mysql:// or mariadb://.".into())),
        };
        Ok(Self { driver })
    }

    pub fn with_driver(driver: Arc<dyn Driver>) -> Self {
        Self { driver }
    }

    pub fn dialect(&self) -> Dialect {
        self.driver.dialect()
    }

    /// The most values one statement may carry. Long lists are split to fit.
    pub fn max_values(&self) -> usize {
        self.driver.limits().values
    }

    pub async fn rows(&self, sql: &str, args: &[Val]) -> Result<Vec<Row>, Error> {
        self.driver.query(sql, args).await
    }

    pub async fn row(&self, sql: &str, args: &[Val]) -> Result<Option<Row>, Error> {
        Ok(self.rows(sql, args).await?.into_iter().next())
    }

    /// The first column of the first row, or 0. For counts.
    pub async fn count(&self, sql: &str, args: &[Val]) -> Result<i64, Error> {
        Ok(self.row(sql, args).await?.map_or(0, |r| r.int(0)))
    }

    /// Applies every statement or none, and returns how many rows each one touched.
    pub async fn batch(&self, stmts: &[Stmt]) -> Result<Vec<u64>, Error> {
        if stmts.is_empty() { Ok(vec![]) } else { self.driver.batch(stmts).await }
    }

    pub async fn run(&self, stmt: Stmt) -> Result<u64, Error> {
        Ok(self.batch(&[stmt]).await?[0])
    }

    /// Inserts or updates many rows. Rows are grouped into as few statements as the driver's
    /// limit on values allows, and each group is its own batch: this is for refillable data,
    /// not for changes that must land together.
    pub async fn upsert_many(&self, table: &str, keys: &[&str], columns: &[&str], rows: Vec<Vec<Val>>) -> Result<(), Error> {
        for step in self.upserts(table, keys, columns, rows) {
            self.run(step).await?;
        }
        Ok(())
    }

    /// The same as statements, for putting in a batch of your own. No two rows may have one key.
    pub fn upserts(&self, table: &str, keys: &[&str], columns: &[&str], rows: Vec<Vec<Val>>) -> Vec<Stmt> {
        let per = (self.max_values() / columns.len()).clamp(1, 500);
        let mut rows = rows.into_iter().peekable();
        let mut out = vec![];
        while rows.peek().is_some() {
            let group: Vec<_> = rows.by_ref().take(per).collect();
            let sql = self.dialect().upsert(table, keys, columns, group.len());
            out.push(Stmt::new(sql, group.into_iter().flatten().collect::<Vec<_>>()));
        }
        out
    }

    /// Creates any missing tables and indexes.
    pub async fn create_schema(&self) -> Result<(), Error> {
        for sql in schema::create(self.dialect()) {
            self.driver.define(&sql).await?;
        }
        Ok(())
    }
}
