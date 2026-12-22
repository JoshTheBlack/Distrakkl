//! PostgreSQL, MySQL and MariaDB.

use crate::{Dialect, Driver, Error, Fut, Limits, Row, Stmt, Val};
use sqlx::{
    Any, AnyPool, AssertSqlSafe, Column, Executor, Row as _, ValueRef,
    any::{AnyArguments, AnyPoolOptions, AnyRow},
};
use std::{sync::Arc, time::Duration};

pub struct Remote {
    pool: AnyPool,
    dialect: Dialect,
}

impl Remote {
    pub async fn connect(url: &str) -> Result<Self, Error> {
        sqlx::any::install_default_drivers();
        let dialect = if url.starts_with("postgres") { Dialect::Postgres } else { Dialect::Mysql };
        let pool = AnyPoolOptions::new()
            .max_connections(8)
            .idle_timeout(Duration::from_secs(300))
            .acquire_timeout(Duration::from_secs(10))
            .connect(url)
            .await
            // The driver's own message can include the address with its password, so only the kind is kept.
            .map_err(|e| {
                let why = match e {
                    sqlx::Error::PoolTimedOut => "it did not answer".to_string(),
                    sqlx::Error::Database(d) => format!("it refused, code {}", d.code().unwrap_or_default()),
                    sqlx::Error::Tls(_) => "the secure connection failed".into(),
                    _ => "the connection failed".into(),
                };
                Error::Setup(format!("Could not connect to the database: {why}. Check the address, username and password."))
            })?;
        Ok(Self { pool, dialect })
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::Database(d) if d.is_unique_violation() => Error::Duplicate,
            _ => Error::Failed(e.to_string()),
        }
    }
}

type Query<'q> = sqlx::query::Query<'q, Any, AnyArguments>;

fn bind<'q>(sql: &str, args: &[Val]) -> Query<'q> {
    // Every statement comes from this workspace's own source; values only ever arrive as arguments.
    let mut q = sqlx::query(AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = match a {
            Val::I(v) => q.bind(*v),
            Val::S(s) => q.bind(s.clone()),
            Val::NoInt => q.bind(None::<i64>),
            Val::NoText => q.bind(None::<String>),
        };
    }
    q
}

fn read(row: AnyRow, names: &Arc<[String]>) -> Result<Row, Error> {
    let vals = (0..names.len())
        .map(|i| {
            if row.try_get_raw(i)?.is_null() {
                return Ok(Val::NoText);
            }
            row.try_get::<i64, _>(i).map(Val::I).or_else(|_| row.try_get::<String, _>(i).map(Val::S))
        })
        .collect::<Result<_, sqlx::Error>>()?;
    Ok(Row(names.clone(), vals))
}

impl Driver for Remote {
    fn dialect(&self) -> Dialect {
        self.dialect
    }

    fn limits(&self) -> Limits {
        // Both protocols count values in 16 bits.
        Limits { values: 60_000 }
    }

    fn query<'a>(&'a self, sql: &'a str, args: &'a [Val]) -> Fut<'a, Vec<Row>> {
        Box::pin(async move {
            let rows = bind(&self.dialect.placeholders(sql), args).fetch_all(&self.pool).await?;
            let Some(first) = rows.first() else { return Ok(vec![]) };
            let names: Arc<[String]> = first.columns().iter().map(|c| c.name().to_string()).collect();
            rows.into_iter().map(|r| read(r, &names)).collect()
        })
    }

    fn batch<'a>(&'a self, stmts: &'a [Stmt]) -> Fut<'a, Vec<u64>> {
        Box::pin(async move {
            let mut tx = self.pool.begin().await?;
            let mut counts = Vec::with_capacity(stmts.len());
            for s in stmts {
                let n = bind(&self.dialect.placeholders(&s.sql), &s.args).execute(&mut *tx).await?.rows_affected();
                if s.expect.is_some_and(|e| e != n) {
                    tx.rollback().await?;
                    return Err(Error::Conflict);
                }
                counts.push(n);
            }
            tx.commit().await?;
            Ok(counts)
        })
    }

    fn define<'a>(&'a self, sql: &'a str) -> Fut<'a, ()> {
        Box::pin(async move {
            match self.pool.execute(AssertSqlSafe(sql.to_owned())).await {
                // MySQL has no "create index if not exists"; 1061 says the index is already there.
                Err(sqlx::Error::Database(d)) if self.dialect == Dialect::Mysql && d.message().contains("Duplicate key name") => Ok(()),
                Err(e) => Err(Error::Failed(e.to_string())),
                Ok(_) => Ok(()),
            }
        })
    }
}
