//! Pages of someone's calendar that anyone with the address can see.

use crate::{
    App,
    auth::User,
    calendar::{Ask, Card, Kind, Mark, as_date, parse_query, write_query},
    crypto::token,
    drawing::Preview,
    error::{Fail, Res},
    ids::{self, now},
};
use distrakkl_rules::{day, filter::Filter};
use distrakkl_store::{Error, Stmt, vals};
use serde::Serialize;
use std::collections::HashSet;
use utoipa::ToSchema;

#[derive(Serialize, ToSchema)]
pub struct Share {
    pub id: i64,
    /// The whole address, to give to others.
    pub address: String,
    /// Such as "All premieres".
    pub shows: String,
    pub query: String,
    /// Shows only what you're watching.
    pub only_mine: bool,
    /// Written under your posts.
    pub in_posts: bool,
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
    pub kind: Kind,
    pub month: i64,
    pub cards: Vec<Card>,
}

impl App {
    pub async fn shares(&self, u: &User) -> Res<Vec<Share>> {
        let rows = self.db.rows("SELECT id, path, query, picks FROM share WHERE person = ? ORDER BY created, id", &vals![u.id]).await?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let path = r.take(1);
                let kind = parse_query(r.text(2)).map_or(Kind::Premieres, |q| q.0);
                Share {
                    id: r.int(0),
                    address: self.cfg.link(&format!("/{path}")),
                    shows: kind.label().into(),
                    in_posts: u.prefs.link == path,
                    only_mine: r.text(3) == "mine",
                    query: r.take(2),
                }
            })
            .collect())
    }

    /// `ending` makes an address people can remember; without one it can't be guessed.
    pub async fn make_share(&self, u: &User, query: &str, ending: &str, only_mine: bool) -> Res<String> {
        let (kind, filter) = parse_query(query)?;
        if self.shares(u).await?.len() >= 20 {
            return Err(Fail::bad("You have 20 shared pages already. Remove one first."));
        }
        let ending = ending.trim().to_lowercase();
        let path = if ending.is_empty() {
            format!("s/{}", &token()[..22])
        } else if (3..=40).contains(&ending.len()) && ending.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            format!("c/{ending}")
        } else {
            return Err(Fail::bad("The ending can be 3 to 40 letters, digits and dashes."));
        };
        let sql = "INSERT INTO share (id, path, person, query, picks, created) VALUES (?, ?, ?, ?, ?, ?)";
        let args = vals![ids::next(), &path, u.id, write_query(kind, &filter), if only_mine { "mine" } else { "" }, now()];
        match self.db.run(Stmt::new(sql, args)).await {
            Err(Error::Duplicate) => Err(Fail::bad("That ending is taken. Choose another.")),
            r => r.map(|_| self.cfg.link(&format!("/{path}"))).map_err(Fail::from),
        }
    }

    pub async fn remove_share(&self, u: &User, id: i64) -> Res<()> {
        let steps = ["DELETE FROM featured WHERE share = ? AND person = ?", "DELETE FROM share WHERE id = ? AND person = ?"];
        self.db.batch(&steps.map(|sql| Stmt::new(sql, vals![id, u.id]))).await?;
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

    /// The address under someone's posts, as long as the page still exists.
    pub async fn post_link(&self, u: &User) -> Res<Option<String>> {
        if u.prefs.link.is_empty() {
            return Ok(None);
        }
        let there = self.db.count("SELECT COUNT(*) FROM share WHERE path = ? AND person = ?", &vals![&u.prefs.link, u.id]).await?;
        Ok((there > 0).then(|| self.cfg.link(&format!("/{}", u.prefs.link))))
    }

    /// What is behind a shared address. Every way this can fail looks the same from outside.
    pub async fn shared(&self, path: &str, month: Option<i64>) -> Res<Shared> {
        let none = || Fail::new(404, "There's nothing at this address.");
        let sql =
            "SELECT s.person, s.query, s.picks, s.id FROM share s JOIN person p ON p.id = s.person WHERE s.path = ? AND p.disabled = 0";
        let r = self.db.row(sql, &vals![path]).await?.ok_or_else(none)?;
        let owner = self.user(r.int(0)).await?.ok_or_else(none)?;
        // Counted apart from the owner's own use, so that visitors can't lock the owner out.
        self.allow(-owner.id)?;
        self.shown(owner, r.int(3), r.text(1), r.text(2) == "mine", month).await
    }

    /// One month of a shared page.
    async fn shown(&self, owner: User, id: i64, query: &str, only_mine: bool, month: Option<i64>) -> Res<Shared> {
        let (kind, filter) = parse_query(query).unwrap_or((Kind::Premieres, owner.prefs.filter()));
        let this = day::month_of(owner.today());
        let month = month.unwrap_or(this).clamp(this - 24, this + 12);
        let q = Ask { kind, from: day::month_start(month), to: day::month_start(month + 1) - 1, filter, hidden: false };
        let mut cards = if only_mine {
            self.calendar(&owner, &Ask { filter: Filter::default(), ..q }).await?.cards
        } else {
            self.calendar(&owner, &q).await?.cards
        };
        if only_mine {
            cards.retain(|c| c.mark == Mark::Watching);
        }
        cards.truncate(1_500);
        Ok(Shared { id, owner, kind, month, cards })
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
        let share = self.shares(u).await?.into_iter().find(|s| s.id == share).ok_or_else(|| Fail::missing("shared page"))?;
        let s = self.shown(u.clone(), share.id, &share.query, share.only_mine, month).await?;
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
