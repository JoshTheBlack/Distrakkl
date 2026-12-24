//! SQLite, called directly.
//!
//! Reads run in parallel on a few connections, each on a blocking thread. Writes share one
//! connection, because SQLite allows a single writer and queueing here is cheaper than colliding.

use crate::{Dialect, Driver, Error, Fut, Limits, Row, Stmt, Val};
use rusqlite::{Connection, OpenFlags, params_from_iter, types::ValueRef};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::{Mutex as Queue, Semaphore};

const READERS: usize = 4;

pub struct Sqlite {
    writer: Arc<Mutex<Connection>>,
    /// Makes writers wait without holding a thread each.
    turn: Queue<()>,
    readers: Arc<Mutex<Vec<Connection>>>,
    free: Arc<Semaphore>,
}

/// A reader on loan. It goes back however the query ends, or there would soon be none left.
struct Loan {
    reader: Option<Connection>,
    home: Arc<Mutex<Vec<Connection>>>,
}

impl Drop for Loan {
    fn drop(&mut self) {
        self.home.lock().unwrap_or_else(PoisonError::into_inner).extend(self.reader.take());
    }
}

fn open(path: &PathBuf, write: bool) -> rusqlite::Result<Connection> {
    let mode = if write { OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE } else { OpenFlags::SQLITE_OPEN_READ_ONLY };
    let c = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.busy_timeout(Duration::from_secs(10))?;
    if write {
        // WAL lets pages be read while something is being saved. NORMAL can lose the last moments
        // of work in a power cut but can't damage the file.
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "NORMAL")?;
    }
    c.pragma_update(None, "mmap_size", 256 * 1024 * 1024)?;
    c.set_prepared_statement_cache_capacity(64);
    Ok(c)
}

impl Sqlite {
    pub async fn open(path: &str) -> Result<Self, Error> {
        let path = PathBuf::from(path.trim_start_matches("//"));
        blocking(move || {
            // The writer comes first: it creates the file, which a reader can't.
            let writer = open(&path, true).map_err(|e| Error::Setup(format!("Could not open the database file: {e}")))?;
            let readers = (0..READERS).map(|_| open(&path, false)).collect::<Result<Vec<_>, _>>()?;
            Ok(Self {
                writer: Arc::new(Mutex::new(writer)),
                turn: Queue::new(()),
                readers: Arc::new(Mutex::new(readers)),
                free: Arc::new(Semaphore::new(READERS)),
            })
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error::Failed(e.to_string()))?
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error().map(|e| e.extended_code) {
            Some(rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY | rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE) => Error::Duplicate,
            _ => Error::Failed(e.to_string()),
        }
    }
}

impl rusqlite::ToSql for Val {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(match self {
            Val::I(v) => (*v).into(),
            Val::S(s) => s.as_str().into(),
            Val::NoInt | Val::NoText => rusqlite::types::Null.into(),
        })
    }
}

fn read(c: &Connection, sql: &str, args: &[Val]) -> Result<Vec<Row>, Error> {
    let mut st = c.prepare_cached(sql)?;
    let names: Arc<[String]> = st.column_names().map(String::from).collect();
    let mut rows = st.query(params_from_iter(args))?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let vals = (0..names.len())
            .map(|i| {
                Ok(match r.get_ref(i)? {
                    ValueRef::Null => Val::NoText,
                    ValueRef::Integer(v) => Val::I(v),
                    ValueRef::Real(v) => Val::I(v as i64),
                    ValueRef::Text(t) | ValueRef::Blob(t) => Val::S(String::from_utf8_lossy(t).into_owned()),
                })
            })
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.push(Row(names.clone(), vals));
    }
    Ok(out)
}

fn write(c: &mut Connection, stmts: &[Stmt]) -> Result<Vec<u64>, Error> {
    // Asking for the write lock up front means a busy database fails here, not half-way through.
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut counts = Vec::with_capacity(stmts.len());
    for s in stmts {
        let n = tx.prepare_cached(&s.sql)?.execute(params_from_iter(&s.args))? as u64;
        if s.expect.is_some_and(|e| e != n) {
            return Err(Error::Conflict); // dropping the transaction undoes it
        }
        counts.push(n);
    }
    tx.commit()?;
    Ok(counts)
}

impl Driver for Sqlite {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }

    fn limits(&self) -> Limits {
        Limits { values: 32_000 }
    }

    fn query<'a>(&'a self, sql: &'a str, args: &'a [Val]) -> Fut<'a, Vec<Row>> {
        Box::pin(async move {
            let permit = self.free.clone().acquire_owned().await.map_err(|e| Error::Failed(e.to_string()))?;
            let (home, sql, args) = (self.readers.clone(), sql.to_owned(), args.to_vec());
            blocking(move || {
                // Kept until the reader is back. Whoever asked may have stopped waiting, and the
                // query goes on regardless.
                let _permit = permit;
                let reader = home.lock().unwrap_or_else(PoisonError::into_inner).pop();
                let loan = Loan { reader, home };
                read(loan.reader.as_ref().ok_or_else(|| Error::Failed("no reader available".into()))?, &sql, &args)
            })
            .await
        })
    }

    fn batch<'a>(&'a self, stmts: &'a [Stmt]) -> Fut<'a, Vec<u64>> {
        Box::pin(async move {
            let _turn = self.turn.lock().await;
            let (writer, stmts) = (self.writer.clone(), stmts.to_vec());
            blocking(move || write(&mut writer.lock().unwrap_or_else(PoisonError::into_inner), &stmts)).await
        })
    }

    fn define<'a>(&'a self, sql: &'a str) -> Fut<'a, ()> {
        Box::pin(async move {
            let _turn = self.turn.lock().await;
            let (writer, sql) = (self.writer.clone(), sql.to_owned());
            blocking(move || Ok(writer.lock().unwrap_or_else(PoisonError::into_inner).execute_batch(&sql)?)).await
        })
    }
}
