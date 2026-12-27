//! Pages of someone's calendar that anyone with the address can see.

use crate::{
    App,
    auth::User,
    calendar::{Ask, Card, Kind, Mark, as_date},
    crypto::token,
    drawing::Preview,
    error::{Fail, Res},
    ids::{self, now},
};
use distrakkl_rules::{day, filter::Filter};
use distrakkl_store::{Error, Stmt, vals};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use utoipa::ToSchema;

#[derive(Serialize, ToSchema)]
pub struct Share {
    pub id: i64,
    /// The whole address, to give to others.
    pub address: String,
    #[serde(flatten)]
    pub page: Page,
    /// Written under your posts.
    pub in_posts: bool,
    /// The address as it is stored.
    #[serde(skip)]
    pub path: String,
}

/// What a shared page shows. It only ever has titles its owner marked as watching.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Page {
    pub kind: Kind,
    /// Posters only, instead of a poster with the facts beside it.
    pub posters: bool,
    /// The time zone days and times are for. Yours when empty.
    pub zone: String,
    /// The month it opens on: empty for the current one, `next`, or one such as 2026-12.
    pub opens: String,
    /// Whether visitors see what you've watched.
    pub seen: bool,
}

impl Default for Page {
    fn default() -> Self {
        Self { kind: Kind::Premieres, posters: false, zone: String::new(), opens: String::new(), seen: false }
    }
}

impl Page {
    pub fn read(options: &str) -> Self {
        let mut p = Self::default();
        for (k, v) in url::form_urlencoded::parse(options.as_bytes()) {
            match &*k {
                "kind" => p.kind = Kind::parse(&v).unwrap_or(p.kind),
                "cards" => p.posters = v == "posters",
                "zone" if TimeZone::get(&v).is_ok() => p.zone = v.into(),
                "opens" => p.opens = v.into(),
                "seen" => p.seen = v == "yes",
                _ => {}
            }
        }
        p
    }

    pub fn write(&self) -> String {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("kind", self.kind.slug());
        let rest = [
            ("cards", if self.posters { "posters" } else { "" }),
            ("zone", &self.zone),
            ("opens", &self.opens),
            ("seen", if self.seen { "yes" } else { "" }),
        ];
        q.extend_pairs(rest.into_iter().filter(|p| !p.1.is_empty()));
        q.finish()
    }

    fn check(&self) -> Res<()> {
        if !self.zone.is_empty() && TimeZone::get(&self.zone).is_err() {
            return Err(Fail::bad("That isn't a time zone the app knows, such as Europe/London."));
        }
        if !["", "next"].contains(&self.opens.as_str()) && day::parse_month(&self.opens).is_none() {
            return Err(Fail::bad("Write the month it opens on as 2026-12."));
        }
        Ok(())
    }
}

/// What a visitor asked to see differently. Nothing of it is kept.
#[derive(Default)]
pub struct Visit {
    pub month: Option<i64>,
    pub kind: Option<Kind>,
    pub zone: Option<String>,
}

/// An address that was given out and is kept from being used by anyone else.
#[derive(Serialize, ToSchema)]
pub struct Retired {
    /// The end of the address, such as c/films.
    pub path: String,
    /// Whose it was, if they are still here. They can take it back themselves.
    pub owner: Option<String>,
    pub at: i64,
}

/// Keeps the readable addresses of someone who is leaving from passing to anyone else.
pub fn retire_all(person: i64) -> Stmt {
    let sql = "INSERT INTO retired (path, owner, at) SELECT path, person, created FROM share WHERE person = ? AND path NOT LIKE 's/%'";
    Stmt::new(sql, vals![person])
}

/// The most titles in the picture of a shared page.
pub const MOST: usize = 10;

/// A title that could be in the picture of a shared page.
#[derive(Serialize, ToSchema)]
pub struct Feature {
    pub title: i64,
    pub name: String,
    /// Its first day that month, such as 2026-10-05.
    #[serde(serialize_with = "as_date")]
    #[schema(value_type = String)]
    pub day: i64,
    /// Such as "New series".
    pub occasion: Option<&'static str>,
    /// Whether you chose it.
    pub chosen: bool,
}

/// A shared page and month whose picture is being chosen.
pub struct Choice {
    pub share: Share,
    pub month: i64,
    pub titles: Vec<Feature>,
}

/// What a visitor sees.
pub struct Shared {
    pub id: i64,
    pub owner: User,
    pub page: Page,
    pub kind: Kind,
    pub month: i64,
    pub cards: Vec<Card>,
}

/// The path a page gets: one its owner chose, or one that can't be guessed.
fn new_path(ending: &str) -> Res<String> {
    let ending = ending.trim().to_lowercase();
    if ending.is_empty() {
        Ok(format!("s/{}", &token()[..22]))
    } else if (3..=40).contains(&ending.len()) && ending.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        Ok(format!("c/{ending}"))
    } else {
        Err(Fail::bad("The ending can be 3 to 40 letters, digits and dashes."))
    }
}

/// The address of one month of a shared page.
pub fn in_month(path: &str, month: i64) -> String {
    format!("/{path}?month={}", day::month_name(month))
}

/// Remembers an address that is given up. One that can't be guessed can't be guessed again either.
fn retire(path: &str, owner: i64) -> Vec<Stmt> {
    if path.starts_with("s/") {
        return vec![];
    }
    vec![
        Stmt::new("DELETE FROM retired WHERE path = ?", vals![path]),
        Stmt::new("INSERT INTO retired (path, owner, at) VALUES (?, ?, ?)", vals![path, owner, now()]),
    ]
}

impl App {
    pub async fn shares(&self, u: &User) -> Res<Vec<Share>> {
        let rows = self.db.rows("SELECT id, path, options FROM share WHERE person = ? ORDER BY created, id", &vals![u.id]).await?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let path = r.take(1);
                Share {
                    id: r.int(0),
                    address: self.cfg.link(&format!("/{path}")),
                    in_posts: u.prefs.link == path,
                    page: Page::read(r.text(2)),
                    path,
                }
            })
            .collect())
    }

    async fn share(&self, u: &User, id: i64) -> Res<Share> {
        self.shares(u).await?.into_iter().find(|s| s.id == id).ok_or_else(|| Fail::missing("shared page"))
    }

    /// `ending` makes an address people can remember; without one it can't be guessed.
    pub async fn make_share(&self, u: &User, page: &Page, ending: &str) -> Res<String> {
        page.check()?;
        if self.shares(u).await?.len() >= 20 {
            return Err(Fail::bad("You have 20 shared pages already. Remove one first."));
        }
        let path = new_path(ending)?;
        let sql = "INSERT INTO share (id, path, person, options, created) VALUES (?, ?, ?, ?, ?)";
        let make = Stmt::new(sql, vals![ids::next(), &path, u.id, page.write(), now()]);
        self.claim(u, &path, vec![make]).await?;
        Ok(self.cfg.link(&format!("/{path}")))
    }

    /// Does something that takes an address into use, unless it was somebody else's.
    async fn claim(&self, u: &User, path: &str, mut steps: Vec<Stmt>) -> Res<()> {
        // Their own old address is theirs to use again. Any other one left in the list collides
        // with the row written here and undoes everything.
        steps.push(Stmt::new("DELETE FROM retired WHERE path = ? AND owner = ?", vals![path, u.id]));
        steps.push(Stmt::new("INSERT INTO retired (path, owner, at) VALUES (?, ?, 0)", vals![path, u.id]));
        steps.push(Stmt::new("DELETE FROM retired WHERE path = ? AND owner = ? AND at = 0", vals![path, u.id]));
        match self.db.batch(&steps).await {
            Err(Error::Duplicate) => Err(Fail::bad("That ending is taken. Choose another.")),
            Err(Error::Conflict) => Err(Fail::missing("shared page")),
            r => r.map(drop).map_err(Fail::from),
        }
    }

    /// Changes what a page shows. Its address stays.
    pub async fn change_share(&self, u: &User, id: i64, page: &Page) -> Res<()> {
        page.check()?;
        let change = Stmt::new("UPDATE share SET options = ? WHERE id = ? AND person = ?", vals![page.write(), id, u.id]);
        if self.db.run(change).await? == 0 { Err(Fail::missing("shared page")) } else { Ok(()) }
    }

    /// Gives a page a new address. The old one stops working.
    pub async fn move_share(&self, u: &User, id: i64, ending: &str) -> Res<String> {
        let (old, path) = (self.share(u, id).await?, new_path(ending)?);
        if old.path == path {
            return Ok(old.address);
        }
        let mut steps = retire(&old.path, u.id);
        steps.push(
            Stmt::new("UPDATE share SET path = ? WHERE id = ? AND person = ? AND path = ?", vals![&path, id, u.id, &old.path]).expect(1),
        );
        self.claim(u, &path, steps).await?;
        if old.in_posts {
            let mut prefs = u.prefs.clone();
            prefs.link = path.clone();
            self.save_prefs(u, &prefs).await?;
        }
        Ok(self.cfg.link(&format!("/{path}")))
    }

    pub async fn remove_share(&self, u: &User, id: i64) -> Res<()> {
        let old = self.share(u, id).await?;
        let mut steps = retire(&old.path, u.id);
        for sql in ["DELETE FROM featured WHERE share = ? AND person = ?", "DELETE FROM share WHERE id = ? AND person = ?"] {
            steps.push(Stmt::new(sql, vals![id, u.id]));
        }
        self.db.batch(&steps).await?;
        Ok(())
    }

    /// The addresses nobody else can have, for administrators.
    pub async fn retired(&self, by: &User) -> Res<Vec<Retired>> {
        by.needs_admin()?;
        let sql = "SELECT r.path, p.name, r.at FROM retired r LEFT JOIN person p ON p.id = r.owner ORDER BY r.path";
        let rows = self.db.rows(sql, &[]).await?;
        Ok(rows.into_iter().map(|mut r| Retired { path: r.take(0), owner: r.opt_text(1).map(String::from), at: r.int(2) }).collect())
    }

    /// Lets anyone use an address again.
    pub async fn release(&self, by: &User, path: &str) -> Res<()> {
        by.needs_admin()?;
        if self.db.run(Stmt::new("DELETE FROM retired WHERE path = ?", vals![path])).await? == 0 {
            return Err(Fail::missing("address"));
        }
        self.record(&by.name, &format!("Released the address {path}")).await;
        Ok(())
    }

    /// Chooses which shared page is written under someone's posts. 0 for none.
    pub async fn share_in_posts(&self, u: &User, id: i64) -> Res<()> {
        let mut prefs = u.prefs.clone();
        prefs.link = match id {
            0 => String::new(),
            id => {
                let r = self.db.row("SELECT path FROM share WHERE id = ? AND person = ?", &vals![id, u.id]).await?;
                r.ok_or_else(|| Fail::missing("shared page"))?.take(0)
            }
        };
        self.save_prefs(u, &prefs).await
    }

    /// The address under someone's posts for a month, as long as the page still exists. It names the
    /// month, so posts sent early or read much later still lead to what they are about.
    pub async fn post_link(&self, u: &User, month: i64) -> Res<Option<String>> {
        if u.prefs.link.is_empty() {
            return Ok(None);
        }
        let there = self.db.count("SELECT COUNT(*) FROM share WHERE path = ? AND person = ?", &vals![&u.prefs.link, u.id]).await?;
        Ok((there > 0).then(|| self.cfg.link(&in_month(&u.prefs.link, month))))
    }

    /// What is behind a shared address. Every way this can fail looks the same from outside.
    pub async fn shared(&self, path: &str, v: Visit) -> Res<Shared> {
        let none = || Fail::new(404, "There's nothing at this address.");
        let sql = "SELECT s.person, s.options, s.id FROM share s JOIN person p ON p.id = s.person WHERE s.path = ? AND p.disabled = 0";
        let r = self.db.row(sql, &vals![path]).await?.ok_or_else(none)?;
        let owner = self.user(r.int(0)).await?.ok_or_else(none)?;
        // Counted apart from the owner's own use, so that visitors can't lock the owner out.
        self.allow(-owner.id)?;
        self.shown(owner, r.int(2), Page::read(r.text(1)), v).await
    }

    /// One month of a shared page.
    async fn shown(&self, mut owner: User, id: i64, page: Page, v: Visit) -> Res<Shared> {
        let zone = v.zone.as_deref().unwrap_or(&page.zone);
        if let Ok(z) = TimeZone::get(zone)
            && !zone.is_empty()
        {
            (owner.zone, owner.zone_name) = (z, zone.to_string());
        }
        let this = day::month_of(owner.today());
        let opens = if page.opens == "next" { this + 1 } else { day::parse_month(&page.opens).unwrap_or(this) };
        let month = v.month.unwrap_or(opens).clamp(this - 24, this + 12);
        let kind = v.kind.unwrap_or(page.kind);
        let q = Ask { mine: true, ..Ask::new(kind, day::month_start(month), day::month_start(month + 1) - 1, Filter::default()) };
        let mut cards = self.calendar(&owner, &q).await?.cards;
        cards.retain(|c| c.mark == Mark::Watching);
        cards.truncate(1_500);
        // What the owner has seen is theirs to tell, and which titles they marked is why they are here.
        for c in &mut cards {
            (c.seen, c.mark) = (c.seen && page.seen, Mark::None);
        }
        Ok(Shared { id, owner, page, kind, month, cards })
    }

    pub async fn featured(&self, share: i64, month: i64) -> Res<HashSet<i64>> {
        let rows = self.db.rows("SELECT title FROM featured WHERE share = ? AND month = ?", &vals![share, month]).await?;
        Ok(rows.iter().map(|r| r.int(0)).collect())
    }

    pub async fn preview(&self, s: &Shared) -> Res<Preview> {
        Ok(Preview::new(s, &self.featured(s.id, s.month).await?))
    }

    /// What could be in the picture of one of someone's shared pages. This month when it isn't named.
    pub async fn could_feature(&self, u: &User, share: i64, month: Option<i64>) -> Res<Choice> {
        let share = self.share(u, share).await?;
        let s = self.shown(u.clone(), share.id, share.page.clone(), Visit { month, ..Visit::default() }).await?;
        let (chosen, mut seen) = (self.featured(share.id, s.month).await?, HashSet::new());
        let titles = s.cards.into_iter().filter(|c| seen.insert(c.title)).map(|c| Feature {
            occasion: c.occasion(),
            chosen: chosen.contains(&c.title),
            title: c.title,
            name: c.name,
            day: c.day,
        });
        Ok(Choice { month: s.month, titles: titles.collect(), share })
    }

    /// Chooses which titles are certain to be in the picture that month. The best known fill what is left.
    pub async fn feature(&self, u: &User, share: i64, month: i64, titles: &[i64]) -> Res<()> {
        let could = self.could_feature(u, share, Some(month)).await?;
        if could.month != month {
            return Err(Fail::bad("A shared page goes from two years back to a year ahead."));
        }
        let titles: HashSet<i64> = titles.iter().copied().collect();
        if titles.len() > MOST {
            return Err(Fail::bad(format!("The picture has room for {MOST} titles.")));
        }
        if titles.iter().any(|t| !could.titles.iter().any(|c| c.title == *t)) {
            return Err(Fail::bad("The page doesn't show one of those titles that month."));
        }
        let mut steps = vec![Stmt::new("DELETE FROM featured WHERE share = ? AND month = ?", vals![share, month])];
        let sql = "INSERT INTO featured (share, month, title, person) VALUES (?, ?, ?, ?)";
        steps.extend(titles.iter().map(|t| Stmt::new(sql, vals![share, month, *t, u.id])));
        self.db.batch(&steps).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_page_reads_back_as_it_was() {
        let p = Page { kind: Kind::Finales, posters: true, zone: "Europe/London".into(), opens: "next".into(), seen: true };
        assert_eq!(Page::read(&p.write()), p);
        assert_eq!(Page::read(""), Page::default());
        assert!(!Page::read("kind=all").seen, "what someone watched stays private unless they say so");
        assert!(Page { opens: "soon".into(), ..p.clone() }.check().is_err());
        assert!(Page { zone: "Mars/Base".into(), ..p }.check().is_err());
    }

    #[test]
    fn a_link_to_a_month_names_it() {
        assert_eq!(in_month("c/films", day::parse_month("2027-01").unwrap()), "/c/films?month=2027-01");
    }

    #[test]
    fn endings_are_tidied_or_refused() {
        assert_eq!(new_path(" My-Films ").unwrap(), "c/my-films");
        assert!(new_path("").unwrap().len() > 20);
        assert!(new_path("a b").is_err() && new_path("ab").is_err());
    }
}
