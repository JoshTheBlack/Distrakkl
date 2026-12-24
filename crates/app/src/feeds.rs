//! Calendars that other programs subscribe to.

use crate::{
    App,
    auth::User,
    calendar::{Ask, Kind, parse_query, write_query},
    crypto::{hash, token},
    error::{Fail, Res},
    ids::{self, now},
};
use distrakkl_rules::ics;
use distrakkl_store::{Stmt, vals};
use serde::Serialize;
use utoipa::ToSchema;

#[derive(Serialize, ToSchema)]
pub struct Feed {
    pub id: i64,
    pub name: String,
    /// Such as "Finales".
    pub shows: String,
    pub query: String,
    /// Entries without a time, at the top of the day.
    pub all_day: bool,
    pub last_used: i64,
}

/// The most entries in one feed. Google stops reading very large ones.
const MOST: usize = 4_000;

impl App {
    pub async fn feeds(&self, u: &User) -> Res<Vec<Feed>> {
        let rows = self.db.rows("SELECT id, name, query, all_day, used FROM feed WHERE person = ? ORDER BY name, id", &vals![u.id]).await?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let query = r.take(2);
                let shows = parse_query(&query).map_or(String::new(), |q| q.0.label().into());
                Feed { id: r.int(0), name: r.take(1), shows, query, all_day: r.flag(3), last_used: r.int(4) }
            })
            .collect())
    }

    /// Returns its address, which is only known here and now.
    pub async fn make_feed(&self, u: &User, name: &str, query: &str, all_day: bool) -> Res<String> {
        let (kind, filter) = parse_query(query)?;
        if self.db.count("SELECT COUNT(*) FROM feed WHERE person = ?", &vals![u.id]).await? >= 30 {
            return Err(Fail::bad("You have 30 calendars already. Remove one first."));
        }
        let name: String =
            Some(name.trim()).filter(|n| !n.is_empty()).unwrap_or("Distrakkl").chars().filter(|c| !c.is_control()).take(60).collect();
        let secret = token();
        let sql = "INSERT INTO feed (id, hash, person, name, query, all_day, created, used) VALUES (?, ?, ?, ?, ?, ?, ?, 0)";
        let args = vals![ids::next(), hash(&secret), u.id, name, write_query(kind, &filter), all_day, now()];
        self.db.run(Stmt::new(sql, args)).await?;
        Ok(self.cfg.link(&format!("/feed/{secret}.ics")))
    }

    pub async fn remove_feed(&self, u: &User, id: i64) -> Res<()> {
        self.db.run(Stmt::new("DELETE FROM feed WHERE id = ? AND person = ?", vals![id, u.id])).await?;
        Ok(())
    }

    /// The feed itself, and the same without the moment it was written, for telling whether it
    /// changed.
    pub async fn feed(&self, secret: &str) -> Res<(String, String)> {
        let sql = "SELECT f.id, f.person, f.name, f.query, f.all_day, f.used FROM feed f JOIN person p ON p.id = f.person WHERE f.hash = ? AND p.disabled = 0";
        let r = self.db.row(sql, &vals![hash(secret)]).await?.ok_or_else(|| Fail::new(404, "There is no such calendar."))?;
        // Counted apart from the owner's own use: whoever has the address could lock them out otherwise.
        self.allow(-r.int(1))?;
        let u = self.user(r.int(1)).await?.ok_or_else(|| Fail::missing("person"))?;
        let (kind, filter) = parse_query(r.text(3))?;
        // A little of the past stays, so that yesterday evening doesn't vanish overnight.
        let q = Ask::new(kind, u.today() - 30, u.today() + if kind == Kind::All { 30 } else { 180 }, filter);
        let mut found = self.calendar(&u, &q).await?;
        found.cards.truncate(MOST);
        let entries: Vec<ics::Entry> = found
            .cards
            .into_iter()
            .map(|c| {
                let notes: Vec<&str> = [c.occasion().unwrap_or(""), &c.network, if c.episodes == 1 { &c.episode_name } else { "" }]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect();
                ics::Entry {
                    key: format!("{}-{}-{}", c.title, c.season, if c.movie { c.release.replace(' ', "-") } else { c.first.to_string() }),
                    title: if c.movie { format!("{} ({})", c.name, c.release.to_lowercase()) } else { format!("{} {}", c.name, c.code()) },
                    day: c.day,
                    at: c.at,
                    minutes: ics::minutes(c.runtime, c.episodes),
                    notes: notes.join("\n"),
                    link: self.cfg.link(&format!("/title/{}", c.title)),
                }
            })
            .collect();
        if now() - r.int(5) > 3_600 {
            self.db.run(Stmt::new("UPDATE feed SET used = ? WHERE id = ?", vals![now(), r.int(0)])).await?;
        }
        let write = |at| ics::write(r.text(2), self.cfg.host(), &entries, r.flag(4), at);
        Ok((write(now()), write(0)))
    }
}
