//! Pages of someone's calendar that anyone with the address can see.

use crate::{
    App,
    auth::User,
    calendar::{Ask, Card, Kind, Mark, parse_query, write_query},
    crypto::token,
    error::{Fail, Res},
    ids::{self, now},
};
use distrakkl_rules::{day, filter::Filter};
use distrakkl_store::{Error, Stmt, vals};
use serde::Serialize;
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

/// What a visitor sees.
pub struct Shared {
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
        self.db.run(Stmt::new("DELETE FROM share WHERE id = ? AND person = ?", vals![id, u.id])).await?;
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
        let sql = "SELECT s.person, s.query, s.picks FROM share s JOIN person p ON p.id = s.person WHERE s.path = ? AND p.disabled = 0";
        let r = self.db.row(sql, &vals![path]).await?.ok_or_else(none)?;
        let owner = self.user(r.int(0)).await?.ok_or_else(none)?;
        // Counted apart from the owner's own use, so that visitors can't lock the owner out.
        self.allow(-owner.id)?;
        let (kind, filter) = parse_query(r.text(1)).unwrap_or((Kind::Premieres, owner.prefs.filter()));
        let this = day::month_of(owner.today());
        let month = month.unwrap_or(this).clamp(this - 24, this + 12);
        let q = Ask { kind, from: day::month_start(month), to: day::month_start(month + 1) - 1, filter, hidden: false };
        let mut cards = if r.text(2) == "mine" {
            self.calendar(&owner, &Ask { filter: Filter::default(), ..q }).await?.cards
        } else {
            self.calendar(&owner, &q).await?.cards
        };
        if r.text(2) == "mine" {
            cards.retain(|c| c.mark == Mark::Watching);
        }
        cards.truncate(1_500);
        Ok(Shared { owner, kind, month, cards })
    }
}
