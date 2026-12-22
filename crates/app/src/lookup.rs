//! Asking services about one title, because somebody is looking at it or for it now.

use crate::{
    App,
    error::{Fail, Res},
    ids::now,
    sources::{list, s},
    titles::{TITLE, Title, title},
};
use distrakkl_rules::text::sort_key;
use distrakkl_store::vals;
use serde::Serialize;
use std::{collections::HashSet, time::Duration};
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub struct Actor {
    pub name: String,
    pub role: String,
    pub picture: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Video {
    /// Its number at YouTube.
    pub key: String,
    pub name: String,
    /// Such as Trailer or Teaser.
    pub kind: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Extras {
    pub cast: Vec<Actor>,
    pub videos: Vec<Video>,
}

impl App {
    async fn tmdb_number(&self, id: i64) -> Res<Option<(bool, String)>> {
        let sql = "SELECT t.movie, r.ref FROM title t JOIN title_ref r ON r.title = t.id AND r.source = 'tmdb' AND r.movie = t.movie WHERE t.id = ? ORDER BY r.ref LIMIT 1";
        Ok(self.db.row(sql, &vals![id]).await?.map(|mut r| (r.flag(0), r.take(1))))
    }

    /// Makes sure a title somebody opens is described in full, all its seasons included. A
    /// service that doesn't answer in time costs a complete panel, never the panel.
    pub async fn freshen(&self, id: i64) {
        let work = async {
            let Some((movie, number)) = self.tmdb_number(id).await? else { return Ok(()) };
            let sql = "SELECT t.described, (SELECT COUNT(*) FROM season s WHERE s.title = t.id AND s.number > 0), (SELECT MAX(s.number) FROM season s WHERE s.title = t.id) FROM title t WHERE t.id = ?";
            let Some(r) = self.db.row(sql, &vals![id]).await? else { return Ok(()) };
            let whole = movie || r.opt_int(2).is_some_and(|last| r.int(1) == last);
            if r.int(0) > now() - 7 * 86_400 && whole {
                return Ok(());
            }
            let all: Vec<i64> = (0..19).collect();
            if let Some(f) = self.tmdb_title(movie, &number, (!movie).then_some(&all[..])).await? {
                self.store(&[f], true).await?;
            }
            Ok::<_, Fail>(())
        };
        match tokio::time::timeout(Duration::from_secs(4), work).await {
            Ok(Err(f)) if f.status != 424 => f.log(),
            _ => {}
        }
    }

    /// Fetches seasons in full.
    pub async fn fetch_seasons(&self, id: i64, seasons: &[i64]) -> Res<()> {
        let Some((false, number)) = self.tmdb_number(id).await? else { return Ok(()) };
        if let Some(f) = self.tmdb_title(false, &number, Some(seasons)).await? {
            self.store(&[f], true).await?;
        }
        Ok(())
    }

    /// Cast and videos. None when TMDB doesn't have the title or isn't set up.
    pub async fn extras(&self, id: i64) -> Res<Option<Extras>> {
        let Some((movie, number)) = self.tmdb_number(id).await? else { return Ok(None) };
        if self.setting("tmdb_api_key").is_none() {
            return Ok(None);
        }
        let path = format!("{}/{number}", if movie { "movie" } else { "tv" });
        let Some(d) = self.tmdb(&path, &[("append_to_response", "credits,videos")]).await? else { return Ok(None) };
        let cast = list(&d["credits"]["cast"])
            .take(12)
            .map(|c| Actor {
                name: s(&c["name"]),
                role: s(&c["character"]),
                picture: Some(s(&c["profile_path"]))
                    .filter(|p| !p.is_empty())
                    .and_then(|p| self.poster(&format!("https://image.tmdb.org/t/p/w500{p}"), 84)),
            })
            .collect();
        let mut videos: Vec<Video> = list(&d["videos"]["results"])
            .filter(|v| v["site"] == "YouTube")
            .map(|v| Video { key: s(&v["key"]), name: s(&v["name"]), kind: s(&v["type"]) })
            // It becomes part of an address, so it has to look like what it is.
            .filter(|v| v.key.len() < 20 && v.key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
            .collect();
        videos.sort_by_key(|v| match v.kind.as_str() {
            "Trailer" => 0,
            "Teaser" => 1,
            _ => 2,
        });
        videos.truncate(12);
        Ok(Some(Extras { cast, videos }))
    }

    /// Titles by name: TMDB's answer where it can be had, with what is already here. The second
    /// part says why, when TMDB couldn't be asked.
    pub async fn search(&self, words: &str) -> Res<(Vec<Title>, Option<String>)> {
        let words: String = words.chars().filter(|c| !c.is_control()).take(100).collect();
        let (mut ids, mut note) = (vec![], None);
        match self.tmdb_search(&words).await {
            Ok(found) => ids.extend(self.store(&found, true).await?.into_iter().flatten()),
            Err(f) => {
                f.log();
                note = Some(format!("{} These are the titles already here.", f.message));
            }
        }
        let key = sort_key(&words);
        let like = key.replace(['%', '_', '\\'], " ");
        let here = "SELECT id FROM title WHERE sort LIKE ? ORDER BY CASE WHEN sort = ? THEN 0 ELSE 1 END, described DESC LIMIT 30";
        let mut local = self.db.rows(here, &vals![format!("{like}%"), &key]).await?;
        if local.len() < 5 && like.trim().chars().count() > 2 {
            local.extend(self.db.rows(here, &vals![format!("%{like}%"), &key]).await?);
        }
        ids.extend(local.iter().map(|r| r.int(0)));
        let mut once = HashSet::new();
        ids.retain(|i| once.insert(*i));
        let mut all =
            self.about(&format!("SELECT {TITLE} FROM title t WHERE t.id IN ({{}})"), &ids).await?.iter().map(title).collect::<Vec<_>>();
        all.sort_by_key(|t| ids.iter().position(|i| *i == t.id));
        Ok((all, note))
    }
}
