//! What is new on a month of someone's calendar since they last said they had seen it all.
//!
//! What was there is written down title by title. A date alone couldn't tell of a show that moved
//! into the month, and a number couldn't tell when as many came as went.

use crate::{
    App,
    auth::User,
    calendar::{Ask, Found, Kind, Mark},
    error::Res,
    ids::now,
};
use distrakkl_store::{Stmt, vals};
use std::collections::BTreeSet;

/// A title and a season, which is 0 for a film.
pub type Entry = (i64, i64);

pub fn write(all: &BTreeSet<Entry>) -> String {
    all.iter().map(|(t, s)| format!("{t}-{s}")).collect::<Vec<_>>().join(" ")
}

pub fn read(text: &str) -> BTreeSet<Entry> {
    text.split(' ').filter_map(|e| e.split_once('-')).filter_map(|(t, s)| Some((t.parse().ok()?, s.parse().ok()?))).collect()
}

/// Which calendars say what is new. Every episode would be far too much, and what someone watches
/// isn't news to them.
fn keeps(kind: Kind) -> bool {
    matches!(kind, Kind::Series | Kind::Premieres | Kind::Finales | Kind::Movies)
}

/// The calendars that are up to date once this one is: a new show is on both kinds of premieres.
fn alike(kind: Kind) -> &'static [Kind] {
    match kind {
        Kind::Series | Kind::Premieres => &[Kind::Series, Kind::Premieres],
        Kind::Finales => &[Kind::Finales],
        _ => &[Kind::Movies],
    }
}

impl App {
    async fn known_on(&self, person: i64, kind: Kind, month: i64) -> Res<Option<String>> {
        let sql = "SELECT titles FROM known WHERE person = ? AND kind = ? AND month = ?";
        Ok(self.db.row(sql, &vals![person, kind.slug(), month]).await?.map(|mut r| r.take(0)))
    }

    /// A month of a calendar, with what is new on it marked as such. What someone marks as watching
    /// or hides has been seen, so it isn't new any more.
    pub async fn month_with_news(&self, u: &User, month: i64, ask: &Ask) -> Res<Found> {
        if !keeps(ask.kind) {
            return self.calendar(u, ask).await;
        }
        let known = self.known_on(u.id, ask.kind, month).await?.map(|t| read(&t));
        let mut since = None;
        if known.is_none() {
            // The first time, the last visit is the best there is to go by. Without one nothing is new.
            let sql = "SELECT MAX(at) FROM tally WHERE person = ? AND kind = ? AND month = ?";
            let at = self.db.row(sql, &vals![u.id, ask.kind.slug(), month]).await?.and_then(|r| r.opt_int(0));
            since = Some(at.unwrap_or(i64::MAX));
        }
        let mut found = self.calendar(u, &Ask { since, ..ask.clone() }).await?;
        if let Some(known) = &known {
            for c in &mut found.cards {
                c.new = !known.contains(&(c.title, c.season));
            }
        }
        // An administrator looking through someone's eyes isn't them.
        if known.is_none() && u.seen_by.is_none() {
            let new: BTreeSet<Entry> = found.cards.iter().filter(|c| c.new).map(|c| (c.title, c.season)).collect();
            let old = found.listed.iter().map(|l| l.0).filter(|e| !new.contains(e)).collect();
            let row = vals![u.id, ask.kind.slug(), month, write(&old), now()].to_vec();
            self.db.upsert_many("known", &["person", "kind", "month"], &["person", "kind", "month", "titles", "at"], vec![row]).await?;
        }
        for c in &mut found.cards {
            c.new &= c.mark == Mark::None && c.left_out.is_none();
        }
        Ok(found)
    }

    /// Someone has seen what is new on a month: these, or everything there is when none are named.
    pub async fn seen_news(&self, u: &User, kind: Kind, month: i64, which: Option<BTreeSet<Entry>>) -> Res<()> {
        if !keeps(kind) {
            return Ok(());
        }
        let which = match which {
            Some(w) => w,
            None => {
                let (from, to) = Ask::month(month);
                self.calendar(u, &Ask::new(kind, from, to, Default::default())).await?.listed.iter().map(|l| l.0).collect()
            }
        };
        let mut steps = vec![];
        for k in alike(kind) {
            // A calendar they never opened that month has nothing to bring up to date.
            let Some(before) = self.known_on(u.id, *k, month).await? else { continue };
            let mut all = read(&before);
            all.extend(&which);
            let sql = "UPDATE known SET titles = ?, at = ? WHERE person = ? AND kind = ? AND month = ? AND titles = ?";
            let after = write(&all);
            if after != before {
                steps.push(Stmt::new(sql, vals![after, now(), u.id, k.slug(), month, before]).expect(1));
            }
        }
        self.db.batch(&steps).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_known_reads_back_as_it_was() {
        let all = BTreeSet::from([(1_234_567_890_123_456, 0), (7, 12)]);
        assert_eq!(read(&write(&all)), all);
        assert!(read("").is_empty() && read("7 x-1 -").is_empty());
    }
}
