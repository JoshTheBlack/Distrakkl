//! Starting a ranking from the ratings someone already gave at Trakt, Simkl or TMDB.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    ids::{self, now},
    links::Service,
    ranker::{Board, MOST, TIERS},
    sources::{json, list, n, tmdb, trakt},
    titles::{Facts, Found},
};
use distrakkl_store::{Stmt, vals};
use reqwest::Method;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use utoipa::ToSchema;

/// What ratings would do to a list, or did.
#[derive(Debug, Serialize, ToSchema)]
pub struct Seeded {
    /// Ratings the service has.
    pub rated: usize,
    /// How many titles go in each tier, best first.
    #[schema(value_type = Vec<Vec<String>>)]
    pub tiers: Vec<(String, usize)>,
    /// How many of them are new on the board.
    pub added: usize,
    /// Ranked already, or taken off the board, and so left alone.
    pub left: usize,
}

impl Seeded {
    pub fn placed(&self) -> usize {
        self.tiers.iter().map(|t| t.1).sum()
    }
}

/// Which of S, A, B, C, D and F a rating out of ten belongs in. The best few are told apart most,
/// because people do so too.
fn tier_of(rating: i64) -> usize {
    (10 - rating.clamp(5, 10)) as usize
}

fn named(v: &Value, name: &str, movie: bool, refs: Vec<(&'static str, String)>, source: i64) -> Found {
    let facts = Facts { name: crate::sources::s(&v[name]), year: n(&v["year"]), ..Facts::default() };
    Found { movie, refs, source, facts: Some(facts), ..Default::default() }
}

impl App {
    /// Which linked services of someone can be asked for ratings.
    pub async fn rating_services(&self, u: &User) -> Res<Vec<Service>> {
        Ok(self.links(u.id).await?.into_iter().filter(|l| l.linked && !l.broken).map(|l| l.service).collect())
    }

    /// Everything someone rated at a service: the title, the season or 0, and the rating out of ten.
    async fn ratings(&self, u: &User, service: Service) -> Res<Vec<(Found, i64, i64)>> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("A rehearsal copy leaves linked accounts alone."));
        }
        let login = self.login_for(u.id, service).await?;
        let mut out = vec![];
        match service {
            Service::Trakt => {
                let all = json(self.trakt("sync/ratings", &[], Some(&login)).await?, "Trakt").await?;
                for r in list(&all) {
                    let (kind, season) = match r["type"].as_str() {
                        Some("movie") => ("movie", 0),
                        Some("show") => ("show", 0),
                        Some("season") => ("show", n(&r["season"]["number"]).unwrap_or(0)),
                        _ => continue,
                    };
                    // A season without a number, or the specials, isn't something a board holds.
                    if r["type"] == "season" && season == 0 {
                        continue;
                    }
                    let refs = trakt::refs(&r[kind]["ids"]);
                    if let Some(rating) = n(&r["rating"]).filter(|_| !refs.is_empty()) {
                        out.push((named(&r[kind], "title", kind == "movie", refs, crate::facts::source::TRAKT), season, rating));
                    }
                }
            }
            Service::Simkl => {
                let all = self.simkl("sync/ratings", &[], &login).await?;
                for (key, kind) in [("shows", "show"), ("anime", "show"), ("movies", "movie")] {
                    for r in list(&all[key]) {
                        let refs = crate::sources::simkl::refs(&r[kind]["ids"]);
                        if let Some(rating) = n(&r["user_rating"]).filter(|x| *x > 0 && !refs.is_empty()) {
                            out.push((named(&r[kind], "title", kind == "movie", refs, crate::facts::source::SIMKL), 0, rating));
                        }
                    }
                }
            }
            Service::Tmdb => {
                let sql = "SELECT remote FROM link WHERE person = ? AND service = 'tmdb'";
                let account = self.db.row(sql, &vals![u.id]).await?.ok_or_else(|| Fail::bad("That account isn't linked."))?;
                for (kind, movie) in [("tv", false), ("movie", true)] {
                    for page in 1..=100 {
                        let path = format!("4/account/{}/{kind}/rated?page={page}", account.text(0));
                        let r = self.tmdb_v(Method::GET, &path, Some(&login), &Value::Null).await?;
                        for t in list(&r["results"]) {
                            // Half points are allowed there. Half a point more is the kinder way to round.
                            if let Some(rating) = t["account_rating"]["value"].as_f64() {
                                out.push((tmdb::brief(t, movie), 0, rating.round() as i64));
                            }
                        }
                        if page >= n(&r["total_pages"]).unwrap_or(1) {
                            break;
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Puts titles in a list by the ratings someone gave them. What is ranked already never moves.
    /// Without `commit`, only says what it would do.
    pub async fn seed(&self, u: &User, b: &Board, list: i64, service: Service, commit: bool) -> Res<Seeded> {
        let l = b.lists.iter().find(|l| l.id == list).ok_or_else(|| Fail::missing("list"))?;
        let rated = self.ratings(u, service).await?;
        let found: Vec<Found> = rated.iter().map(|r| r.0.clone()).collect();
        let ids = self.store(&found, true).await?;
        // Rated twice under two numbers: the higher one counts.
        let mut scores: HashMap<(i64, i64), i64> = HashMap::new();
        for ((f, season, rating), id) in rated.iter().zip(ids) {
            if let Some(id) = id.filter(|_| l.rules.movie.is_none_or(|m| m == f.movie)) {
                scores.entry((id, *season)).and_modify(|r| *r = *rating.max(r)).or_insert(*rating);
            }
        }
        let placed: HashSet<(i64, i64)> = b.lists.iter().flat_map(|l| l.ranked()).map(|i| (i.title, i.season)).collect();
        let taken: HashSet<(i64, i64)> = self.removed_items(u, b.id).await?.iter().map(|r| (r.item.title, r.item.season)).collect();
        let pool: HashSet<(i64, i64)> = b.pool.iter().map(|i| (i.title, i.season)).collect();
        let before = scores.len();
        // Ranked as a whole or by the season, a show has its place.
        let seasons: HashSet<i64> = b.items().filter(|i| i.season > 0).map(|i| i.title).collect();
        scores.retain(|k, _| {
            let twice = if k.1 == 0 { seasons.contains(&k.0) } else { placed.contains(&(k.0, 0)) };
            !twice && !placed.contains(k) && !taken.contains(k)
        });
        // One that waits in the pool as a whole makes way for its seasons.
        let whole: HashSet<i64> = scores.keys().filter(|k| k.1 > 0).map(|k| k.0).collect();
        let whole: Vec<i64> = whole.into_iter().filter(|t| pool.contains(&(*t, 0)) && !scores.contains_key(&(*t, 0))).collect();
        let mut order: Vec<((i64, i64), i64)> = scores.into_iter().collect();
        order.sort_unstable_by_key(|(k, r)| (-r, *k));
        let added = order.iter().filter(|(k, _)| !pool.contains(k)).count();
        if b.count() + added > MOST {
            return Err(Fail::bad(format!("A board can hold {MOST} titles. This one has {}, and there would be {added} more.", b.count())));
        }
        let mut groups: BTreeMap<usize, Vec<(i64, i64)>> = BTreeMap::new();
        for (k, r) in order {
            groups.entry(tier_of(r)).or_default().push(k);
        }
        let done = Seeded {
            rated: rated.len(),
            tiers: groups.iter().map(|(t, all)| (TIERS[*t].0.to_string(), all.len())).collect(),
            added,
            left: before - groups.values().map(Vec::len).sum::<usize>(),
        };
        if !commit || groups.is_empty() {
            return Ok(done);
        }
        let (mut steps, mut rows, mut last): (Vec<Stmt>, _, _) = (vec![], vec![], l.tiers.len() as i64);
        for (t, all) in groups {
            let (name, colour) = TIERS[t];
            let there = l.tiers.iter().find(|x| x.name.eq_ignore_ascii_case(name));
            let tier = there.map_or_else(ids::next, |x| x.id);
            if there.is_none() {
                steps.push(Self::tier_row(tier, list, name, colour, last));
                last += 1;
            }
            let from = there.and_then(|x| x.items.last()).map_or(0, |i| i.position + 1);
            rows.extend(
                all.iter().enumerate().map(|(i, k)| vals![b.id, k.0, k.1, list, tier, from + i as i64, now(), None::<i64>].to_vec()),
            );
        }
        steps.extend(
            whole.iter().map(|t| Stmt::new("DELETE FROM board_item WHERE board = ? AND title = ? AND season = 0", vals![b.id, *t])),
        );
        let columns = ["board", "title", "season", "list", "tier", "position", "added", "removed"];
        steps.extend(self.db.upserts("board_item", &columns[..3], &columns, rows));
        self.change_board(u, b.id, b.version, steps).await?;
        Ok(done)
    }

    /// The other films of the collection a film belongs to. Asked for when somebody wants them.
    pub async fn collection(&self, title: i64) -> Res<Vec<i64>> {
        let sql = "SELECT ref FROM title_ref WHERE title = ? AND movie = 1 AND source = 'tmdb'";
        let none = || Fail::bad("TMDB doesn't know a collection this belongs to.");
        let number = self.db.row(sql, &vals![title]).await?.ok_or_else(none)?;
        let film = self.tmdb(&format!("movie/{}", number.text(0)), &[]).await?.ok_or_else(none)?;
        let id = n(&film["belongs_to_collection"]["id"]).ok_or_else(none)?;
        let all = self.tmdb(&format!("collection/{id}"), &[]).await?.ok_or_else(none)?;
        let parts: Vec<Found> = list(&all["parts"]).map(|p| tmdb::brief(p, true)).collect();
        Ok(self.store(&parts, true).await?.into_iter().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_become_tiers() {
        let got: Vec<&str> = [10, 9, 8, 7, 6, 5, 1, 0, 11].into_iter().map(|r| TIERS[tier_of(r)].0).collect();
        assert_eq!(got, ["S", "A", "B", "C", "D", "F", "F", "F", "S"]);
    }
}
