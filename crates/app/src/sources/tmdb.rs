//! TMDB, the main source of descriptions, episode lists and film dates.

use super::{ask, json, list, n, s};
use crate::{
    App,
    error::{Fail, Res},
    facts::{source, status},
    titles::{Airing, Facts, Found, Release, Season},
};
use distrakkl_rules::{day, text};
use serde_json::Value;

const API: &str = "https://api.themoviedb.org/3";
/// How many seasons fit in one request, which can have 20 parts.
pub const SEASONS: usize = 17;

fn poster(v: &Value) -> String {
    let p = s(v);
    if p.starts_with('/') { format!("https://image.tmdb.org/t/p/w500{p}") } else { String::new() }
}

fn year(date: &Value) -> Option<i64> {
    s(date).get(..4)?.parse().ok()
}

fn first(v: &Value, key: &str) -> String {
    v.get(0).map(|x| if key.is_empty() { s(x) } else { s(&x[key]) }).unwrap_or_default()
}

/// Out of 100, once enough people have voted for it to mean something.
fn score(d: &Value) -> Option<i64> {
    d["vote_average"].as_f64().filter(|_| n(&d["vote_count"]).unwrap_or(0) > 4).map(|r| (r * 10.0).round() as i64)
}

fn facts(d: &Value, movie: bool) -> Facts {
    let country = [first(&d["origin_country"], ""), first(&d["production_countries"], "iso_3166_1")]
        .into_iter()
        .find(|c| !c.is_empty())
        .unwrap_or_default();
    Facts {
        name: [s(&d["name"]), s(&d["title"])].into_iter().find(|t| !t.is_empty()).unwrap_or_default(),
        year: year(&d[if movie { "release_date" } else { "first_air_date" }]),
        language: s(&d["original_language"]).to_lowercase(),
        country: country.to_lowercase(),
        network: first(&d["networks"], "name"),
        status: status(&s(&d["status"])).into(),
        // By number where possible, because the names come in the language that was asked for.
        genres: text::genre_list(list(&d["genres"]).filter_map(|g| n(&g["id"]).and_then(genre).or(g["name"].as_str()))),
        overview: s(&d["overview"]),
        poster: poster(&d["poster_path"]),
        runtime: n(&d["runtime"]).or_else(|| n(&d["episode_run_time"][0])),
        rating: score(d),
        popularity: d["popularity"].as_f64().map(|p| (p * 100.0).round() as i64),
        age: age(d, movie),
        form: s(&d["type"]).to_lowercase().replace(' ', "-"),
        keywords: keywords(&d["keywords"]),
        imdb: None,
        logo: Some(s(&d["networks"][0]["logo_path"])).filter(|p| p.starts_with('/')).unwrap_or_default(),
    }
}

/// The American rating, which is the one people know from everywhere else. Other countries' are left out:
/// a "16" says nothing without knowing whose it is.
fn age(d: &Value, movie: bool) -> String {
    let all = &d[if movie { "release_dates" } else { "content_ratings" }]["results"];
    let Some(us) = list(all).find(|r| r["iso_3166_1"] == "US") else { return String::new() };
    let rating =
        if movie { list(&us["release_dates"]).map(|r| s(&r["certification"])).find(|c| !c.is_empty()) } else { Some(s(&us["rating"])) };
    rating.map(|r| r.trim().to_lowercase()).filter(|r| r != "nr").unwrap_or_default()
}

fn keywords(k: &Value) -> String {
    let words: Vec<String> = list(&k["results"])
        .chain(list(&k["keywords"]))
        .map(|w| s(&w["name"]).to_lowercase().replace(['|', ','], " ").trim().to_string())
        .filter(|w| !w.is_empty())
        .take(40)
        .collect();
    if words.is_empty() { String::new() } else { format!("|{}|", words.join("|")) }
}

fn refs(d: &Value) -> Vec<(&'static str, String)> {
    let e = &d["external_ids"];
    [("tmdb", s(&d["id"])), ("imdb", s(&e["imdb_id"])), ("tvdb", s(&e["tvdb_id"]))]
        .into_iter()
        .filter(|r| !r.1.is_empty() && r.1 != "0")
        .collect()
}

fn episodes(d: &Value) -> impl Iterator<Item = Airing> + '_ {
    list(&d["episodes"]).filter_map(|e| {
        Some(Airing {
            season: n(&e["season_number"])?,
            number: n(&e["episode_number"])?,
            day: day::parse(&s(&e["air_date"])),
            at: None,
            finale: match s(&e["episode_type"]).as_str() {
                "mid_season" => 1,
                "finale" => 2,
                _ => 0,
            },
            name: Some(s(&e["name"])).filter(|t| !t.starts_with("Episode ")).unwrap_or_default(),
            runtime: n(&e["runtime"]),
            rating: score(e),
        })
    })
}

/// A show and the seasons that came with it.
fn show(d: &Value) -> Found {
    let mut f = Found { movie: false, refs: refs(d), source: source::TMDB, facts: Some(facts(d, false)), ..Default::default() };
    let ended = matches!(f.facts.as_ref().map(|f| f.status.as_str()), Some("ended" | "cancelled"));
    let last = list(&d["seasons"]).filter_map(|x| n(&x["season_number"])).max();
    for x in list(&d["seasons"]) {
        let Some(number) = n(&x["season_number"]) else { continue };
        let whole = &d[format!("season/{number}")];
        if !whole["episodes"].is_array() {
            continue;
        }
        let mut all: Vec<Airing> = episodes(whole).collect();
        // The last episode of a show that is over ends the show, not just the season.
        if ended
            && last == Some(number)
            && let Some(e) = all.last_mut()
        {
            e.finale = 3;
        }
        let name = Some(s(&x["name"])).filter(|t| !t.starts_with("Season ")).unwrap_or_default();
        f.seasons.push(Season {
            number,
            name,
            poster: poster(&x["poster_path"]),
            overview: s(&x["overview"]),
            episodes: n(&x["episode_count"]).unwrap_or(0).max(all.len() as i64),
        });
        f.airings.extend(all);
    }
    f.all_seasons = f.seasons.len() == list(&d["seasons"]).count();
    f
}

fn film(d: &Value) -> Found {
    let mut releases = vec![];
    for r in list(&d["release_dates"]["results"]) {
        let region = s(&r["iso_3166_1"]).to_lowercase();
        for x in list(&r["release_dates"]) {
            // 1 is a premiere for guests, which nobody else can go to.
            let (Some(kind @ 2..=6), Some(day)) = (n(&x["type"]), s(&x["release_date"]).get(..10).and_then(day::parse)) else { continue };
            releases.push(Release { region: region.clone(), kind, day });
        }
    }
    if let Some(day) = day::parse(&s(&d["release_date"])) {
        releases.push(Release { region: String::new(), kind: 0, day });
    }
    // The earliest of several of one kind in one country.
    releases.sort_by(|a, b| (&a.region, a.kind, a.day).cmp(&(&b.region, b.kind, b.day)));
    releases.dedup_by(|a, b| (&a.region, a.kind) == (&b.region, b.kind));
    Found { movie: true, refs: refs(d), source: source::TMDB, facts: Some(facts(d, true)), releases, ..Default::default() }
}

impl App {
    pub async fn tmdb(&self, path: &str, query: &[(&str, &str)]) -> Res<Option<Value>> {
        let key = self.setting("tmdb_api_key").ok_or_else(|| Fail::new(424, "An administrator has to enter a TMDB key first."))?;
        let language = self.setting("tmdb_language");
        let r = ask(&self.paces.tmdb, "TMDB", || {
            let r = self.net.trusted().get(format!("{API}/{path}")).query(query);
            let r = if let Some(l) = &language { r.query(&[("language", l)]) } else { r };
            // TMDB hands out two kinds of key: a long token, and a short one that goes in the address.
            if key.len() > 60 { r.bearer_auth(&key) } else { r.query(&[("api_key", key.as_str())]) }
        })
        .await?;
        if r.status() == 404 { Ok(None) } else { json(r, "TMDB").await.map(Some) }
    }

    /// Everything about one title. For a show, `seasons` says which to list in full; None picks the
    /// ones that matter to a calendar: the last two and whatever comes next.
    pub async fn tmdb_title(&self, movie: bool, id: &str, seasons: Option<&[i64]>) -> Res<Option<Found>> {
        if !id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        if movie {
            return Ok(self
                .tmdb(&format!("movie/{id}"), &[("append_to_response", "external_ids,release_dates,keywords")])
                .await?
                .map(|d| film(&d)));
        }
        let path = format!("tv/{id}");
        let ask_for = |s: &[i64]| {
            s.iter()
                .map(|n| format!("season/{n}"))
                .chain(["external_ids".into(), "content_ratings".into(), "keywords".into()])
                .collect::<Vec<_>>()
                .join(",")
        };
        let guess: Vec<i64> = seasons.map_or(vec![1], |s| s.iter().copied().take(SEASONS).collect());
        let Some(mut d) = self.tmdb(&path, &[("append_to_response", &ask_for(&guess))]).await? else { return Ok(None) };
        if seasons.is_none() {
            let mut all: Vec<i64> = list(&d["seasons"]).filter_map(|x| n(&x["season_number"])).filter(|n| *n > 0).collect();
            all.sort();
            let want: Vec<i64> = all.iter().rev().take(2).copied().filter(|n| !guess.contains(n)).collect();
            if !want.is_empty()
                && let Some(more) = self.tmdb(&path, &[("append_to_response", &ask_for(&want))]).await?
            {
                d = more;
            }
        }
        Ok(Some(show(&d)))
    }

    /// The numbers of shows with an episode, or films released, on a day.
    pub async fn tmdb_on(&self, movie: bool, on: i64, region: &str) -> Res<Vec<Value>> {
        let date = day::date(on).to_string();
        let mut out = vec![];
        for page in 1..=500 {
            let page_text = page.to_string();
            let query: &[(&str, &str)] = if movie {
                &[
                    ("release_date.gte", &date),
                    ("release_date.lte", &date),
                    ("region", region),
                    ("with_release_type", "2|3|4"),
                    ("page", &page_text),
                ]
            } else {
                &[("air_date.gte", &date), ("air_date.lte", &date), ("page", &page_text)]
            };
            let Some(d) = self.tmdb(if movie { "discover/movie" } else { "discover/tv" }, query).await? else { break };
            out.extend(list(&d["results"]).cloned());
            if page >= n(&d["total_pages"]).unwrap_or(0) {
                break;
            }
        }
        Ok(out)
    }

    /// The numbers of titles that changed in the last day or so.
    pub async fn tmdb_changes(&self, movie: bool, since: i64) -> Res<Vec<String>> {
        let mut out = vec![];
        let start = day::date(since).to_string();
        for page in 1..=100 {
            let path = if movie { "movie/changes" } else { "tv/changes" };
            let Some(d) = self.tmdb(path, &[("start_date", &start), ("page", &page.to_string())]).await? else { break };
            out.extend(list(&d["results"]).map(|r| s(&r["id"])));
            if page >= n(&d["total_pages"]).unwrap_or(0) {
                break;
            }
        }
        Ok(out)
    }

    /// Titles matching some words: shows and films together, the likeliest first.
    pub async fn tmdb_search(&self, words: &str) -> Res<Vec<Found>> {
        let Some(d) = self.tmdb("search/multi", &[("query", words)]).await? else { return Ok(vec![]) };
        Ok(list(&d["results"])
            .filter(|r| r["media_type"] == "tv" || r["media_type"] == "movie")
            .map(|r| brief(r, r["media_type"] == "movie"))
            .collect())
    }
}

/// What a list of results says about a title: enough to show it, until it is described fully.
pub fn brief(r: &Value, movie: bool) -> Found {
    let known = r["genre_ids"].as_array().map(|a| a.iter().filter_map(|g| genre(g.as_i64()?)).collect::<Vec<_>>()).unwrap_or_default();
    let facts = Facts { genres: text::genre_list(known), ..facts(r, movie) };
    // Not marked as TMDB's own description, so that a full one is still fetched.
    Found { movie, refs: refs(r), source: source::SIMKL, lister: Some(source::TMDB), facts: Some(facts), ..Default::default() }
}

/// Lists of results give genres as numbers. These haven't changed in years.
fn genre(id: i64) -> Option<&'static str> {
    Some(match id {
        28 => "Action",
        12 => "Adventure",
        16 => "Animation",
        35 => "Comedy",
        80 => "Crime",
        99 => "Documentary",
        18 => "Drama",
        10751 => "Family",
        14 => "Fantasy",
        36 => "History",
        27 => "Horror",
        10402 => "Music",
        9648 => "Mystery",
        10749 => "Romance",
        878 => "Science Fiction",
        53 => "Thriller",
        10752 => "War",
        37 => "Western",
        10759 => "Action & Adventure",
        10762 => "Kids",
        10763 => "News",
        10764 => "Reality",
        10765 => "Sci-Fi & Fantasy",
        10766 => "Soap",
        10767 => "Talk",
        10768 => "War & Politics",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_seasons_listed_in_full_are_taken_as_whole() {
        let d = json!({
            "id": 5, "name": "Show", "status": "Ended", "origin_country": ["GB"], "networks": [{"name": "BBC One"}], "external_ids": {"tvdb_id": 9, "imdb_id": null},
            "type": "Talk Show", "keywords": {"results": [{"name": "Heist"}]}, "content_ratings": {"results": [{"iso_3166_1": "DE", "rating": "16"}, {"iso_3166_1": "US", "rating": "TV-MA"}]},
            "seasons": [{"season_number": 1, "episode_count": 6, "name": "Season 1"}, {"season_number": 2, "episode_count": 2, "name": "The End"}],
            "season/2": {"episodes": [
                {"season_number": 2, "episode_number": 1, "air_date": "2026-10-01", "name": "Episode 1", "episode_type": "standard"},
                {"season_number": 2, "episode_number": 2, "air_date": null, "name": "Last", "episode_type": "finale"}
            ]}
        });
        let f = show(&d);
        assert_eq!((f.seasons.len(), f.all_seasons, f.airings.len()), (1, false, 2));
        assert_eq!((f.airings[1].finale, f.airings[1].day, f.airings[0].name.as_str()), (3, None, ""));
        assert_eq!(f.refs, [("tmdb", "5".to_string()), ("tvdb", "9".to_string())]);
        let x = f.facts.unwrap();
        assert_eq!((x.country.as_str(), x.age.as_str(), x.form.as_str(), x.keywords.as_str()), ("gb", "tv-ma", "talk-show", "|heist|"));
    }

    #[test]
    fn a_film_has_one_day_for_each_kind_of_release_in_each_country() {
        let d = json!({"id": 5, "title": "Film", "release_date": "2026-10-02", "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
            {"type": 1, "release_date": "2026-09-01T00:00:00.000Z"}, {"type": 3, "release_date": "2026-10-09T00:00:00.000Z"},
            {"type": 3, "release_date": "2026-10-02T00:00:00.000Z"}, {"type": 4, "release_date": "2026-12-02T00:00:00.000Z"}]}]}});
        let f = film(&d);
        let got: Vec<_> = f.releases.iter().map(|r| (r.region.as_str(), r.kind, day::date(r.day).to_string())).collect();
        assert_eq!(got, [("", 0, "2026-10-02".into()), ("us", 3, "2026-10-02".into()), ("us", 4, "2026-12-02".into())]);
    }
}
