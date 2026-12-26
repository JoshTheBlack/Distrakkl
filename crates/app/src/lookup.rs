//! Asking services about one title, because somebody is looking at it or for it now.

use crate::{
    App,
    auth::User,
    calendar::{Card, Kind},
    error::{Fail, Res},
    ids::now,
    sources::{list, n, s},
    titles::{TITLE, Title, marks, title},
};
use distrakkl_rules::{day, text::sort_key};
use distrakkl_store::{Val, vals};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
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

/// What there is to show of one episode or film.
#[derive(Default)]
pub struct Scene {
    pub about: String,
    /// A wide picture of it, or else of the whole show.
    pub wide: Option<String>,
}

/// A title found among those already here.
#[derive(Debug, Serialize, ToSchema)]
pub struct Quick {
    #[serde(flatten)]
    pub title: Title,
    /// The next day it's in the calendar, or else the last.
    #[serde(serialize_with = "crate::distrakt::maybe_date")]
    #[schema(value_type = Option<String>)]
    pub day: Option<i64>,
    /// The calendar that has it on that day.
    pub calendar: Kind,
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
            let all: Vec<i64> = (0..crate::sources::tmdb::SEASONS as i64).collect();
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

    /// What TMDB tells of the episodes and films on some cards. It isn't kept: nobody else needs it.
    /// Whatever can't be had in time is left out.
    pub async fn scenes(&self, cards: &[Card]) -> HashMap<(i64, i64, i64), Scene> {
        let mut out = HashMap::new();
        let work = async {
            let mut asked = HashSet::new();
            for c in cards.iter().filter(|c| asked.insert((c.title, c.season))) {
                let Some((movie, number)) = self.tmdb_number(c.title).await? else { continue };
                let season = format!("season/{}", c.season);
                let query = [("append_to_response", season.as_str())];
                let path = format!("{}/{number}", if movie { "movie" } else { "tv" });
                let Some(d) = self.tmdb(&path, if movie { &[] } else { &query }).await? else { continue };
                let picture = |v: &Value| Some(s(v)).filter(|p| p.starts_with('/')).map(|p| format!("https://image.tmdb.org/t/p/w780{p}"));
                let wide = picture(&d["backdrop_path"]);
                if movie {
                    out.insert((c.title, 0, 0), Scene { about: s(&d["overview"]), wide });
                    continue;
                }
                for e in list(&d[&season]["episodes"]) {
                    let still = picture(&e["still_path"]);
                    let key = (c.title, c.season, n(&e["episode_number"]).unwrap_or(0));
                    out.insert(key, Scene { about: s(&e["overview"]), wide: still.or(wide.clone()) });
                }
            }
            Ok::<_, Fail>(())
        };
        match tokio::time::timeout(Duration::from_secs(60), work).await {
            Ok(Err(f)) if f.status != 424 => f.log(),
            _ => {}
        }
        out
    }

    /// Titles already here whose name has these words, with where each is next in the calendar.
    pub async fn quick(&self, u: &User, words: &str) -> Res<Vec<Quick>> {
        let words = crate::people::tidy(words, 100);
        let like = sort_key(&words).replace(['%', '_', '\\'], " ");
        let like = like.trim();
        if words.trim().chars().count() < 2 || like.is_empty() {
            return Ok(vec![]);
        }
        // Those that start with the words first, then the better known ones.
        let sql = format!(
            "SELECT {TITLE} FROM title t WHERE t.sort LIKE ? OR t.sort LIKE ? ORDER BY CASE WHEN t.sort = ? THEN 0 WHEN t.sort LIKE ? THEN 1 ELSE 2 END, COALESCE(t.popularity, 0) DESC, t.id LIMIT 8"
        );
        let args = vals![format!("{like}%"), format!("% {like}%"), like, format!("{like}%")];
        let found: Vec<Title> = self.db.rows(&sql, &args).await?.iter().map(title).collect();
        let ids: Vec<i64> = found.iter().map(|t| t.id).collect();
        // The nearest day to come, else the last there was.
        let sql = format!(
            "SELECT title, MIN(CASE WHEN day >= {0} THEN day END), MAX(day) FROM (SELECT title, day FROM airing WHERE season > 0 UNION ALL SELECT title, day FROM movie_release WHERE kind IN (0, 3, 4) AND region IN ('', ?)) d WHERE title IN ({{}}) GROUP BY title",
            u.today()
        );
        let mut args = vals![self.region()].to_vec();
        args.extend(ids.iter().map(|i| Val::from(*i)));
        let rows = if ids.is_empty() { vec![] } else { self.db.rows(&sql.replace("{}", &marks(ids.len())), &args).await? };
        let mut days: HashMap<i64, i64> = rows.iter().filter_map(|r| Some((r.int(0), r.opt_int(1).or(r.opt_int(2))?))).collect();
        // A calendar goes by the person's own day, and only some of them list a day's episodes.
        let mut first = HashSet::new();
        if !days.is_empty() {
            let each = vec!["(title = ? AND day = ?)"; days.len()].join(" OR ");
            let sql = format!("SELECT title, MIN(number), MIN(at) FROM airing WHERE season > 0 AND ({each}) GROUP BY title");
            let args: Vec<Val> = days.iter().flat_map(|(t, d)| [Val::from(*t), Val::from(*d)]).collect();
            for r in self.db.rows(&sql, &args).await? {
                if r.int(1) == 1 {
                    first.insert(r.int(0));
                }
                if let Some(at) = r.opt_int(2) {
                    days.insert(r.int(0), day::of_moment(at, &u.zone));
                }
            }
        }
        let calendar = |t: &Title| match t.movie {
            true => Kind::Movies,
            _ if first.contains(&t.id) => Kind::Premieres,
            _ => Kind::All,
        };
        Ok(found.into_iter().map(|t| Quick { day: days.get(&t.id).copied(), calendar: calendar(&t), title: t }).collect())
    }

    /// Titles by name: TMDB's answer where it can be had, with what is already here. The second
    /// part says why, when TMDB couldn't be asked.
    pub async fn search(&self, words: &str) -> Res<(Vec<Title>, Option<String>)> {
        let words = crate::people::tidy(words, 100);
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
