//! Values and rows.
//!
//! Only 64-bit integers and text are used, because those behave the same on every engine.
//! Yes/no is 0/1, moments are seconds since 1970, days are days since 1970, and files live in
//! blob storage rather than the database.

use std::sync::Arc;

/// "No value" keeps its type because PostgreSQL refuses an untyped one for a numeric column.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    I(i64),
    S(String),
    NoInt,
    NoText,
}

impl From<i64> for Val {
    fn from(v: i64) -> Self {
        Val::I(v)
    }
}
impl From<bool> for Val {
    fn from(v: bool) -> Self {
        Val::I(v as i64)
    }
}
impl From<&str> for Val {
    fn from(v: &str) -> Self {
        Val::S(v.into())
    }
}
impl From<&String> for Val {
    fn from(v: &String) -> Self {
        Val::S(v.clone())
    }
}
impl From<String> for Val {
    fn from(v: String) -> Self {
        Val::S(v)
    }
}
impl From<Option<i64>> for Val {
    fn from(v: Option<i64>) -> Self {
        v.map_or(Val::NoInt, Val::I)
    }
}
impl From<Option<String>> for Val {
    fn from(v: Option<String>) -> Self {
        v.map_or(Val::NoText, Val::S)
    }
}
impl From<Option<&str>> for Val {
    fn from(v: Option<&str>) -> Self {
        v.map_or(Val::NoText, Val::from)
    }
}

/// Builds a list of [`Val`]s from anything that converts to one.
#[macro_export]
macro_rules! vals {
    ($($v:expr),* $(,)?) => { [$($crate::Val::from($v)),*] };
}

/// One row. Columns are read by position, in the order the query names them.
#[derive(Clone, Debug)]
pub struct Row(pub(crate) Arc<[String]>, pub(crate) Vec<Val>);

impl Row {
    /// 0 when the column holds no value.
    pub fn int(&self, i: usize) -> i64 {
        self.opt_int(i).unwrap_or(0)
    }

    pub fn flag(&self, i: usize) -> bool {
        self.int(i) != 0
    }

    /// Empty when the column holds no value.
    pub fn text(&self, i: usize) -> &str {
        match self.1.get(i) {
            Some(Val::S(s)) => s,
            _ => "",
        }
    }

    pub fn opt_int(&self, i: usize) -> Option<i64> {
        match self.1.get(i) {
            Some(Val::I(v)) => Some(*v),
            _ => None,
        }
    }

    pub fn opt_text(&self, i: usize) -> Option<&str> {
        match self.1.get(i) {
            Some(Val::S(s)) => Some(s),
            _ => None,
        }
    }

    /// Moves the text out, for rows that are about to be thrown away.
    pub fn take(&mut self, i: usize) -> String {
        match self.1.get_mut(i) {
            Some(Val::S(s)) => std::mem::take(s),
            _ => String::new(),
        }
    }

    pub fn columns(&self) -> &[String] {
        &self.0
    }

    pub fn values(&self) -> &[Val] {
        &self.1
    }
}
