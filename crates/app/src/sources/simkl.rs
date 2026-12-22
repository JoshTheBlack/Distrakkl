//! Simkl: its public calendar files, which need no account, and reading a person's own library.

use super::{ask, list, moment, n, s};
use crate::{
    App,
    error::{Fail, Res},
    facts::{source, status},
    titles::{Airing, Facts, Found, Release},
};
use distrakkl_rules::{day, text};
use jiff::tz::TimeZone;
use serde_json::Value;

const FILES: &str = "https://data.simkl.in/calendar/v2";

fn poster(v: &Value) -> String {
    let p = s(v);
    if p.is_empty() { p } else { format!("https://simkl.in/posters/{p}_m.jpg") }
}

/// Titles by the numbers other services give them, which match more surely than names do.
pub fn refs(ids: &Value) -> Vec<(&'static str, String)> {
    let get = |name: &'static str, key: &str| Some((name, s(&ids[key]))).filter(|(_, v)| !v.is_empty() && v != "0" && v.len() <= 60);
    [get("tmdb", "tmdb"), get("simkl", "simkl_id").or(get("simkl", "simkl")), get("tvdb", "tvdb"), get("imdb", "imdb"), get("mal", "mal")]
        .into_iter()
        .flatten()
        .collect()
}

fn facts(m: &Value) -> Facts {
    let released = s(&m["release_date"]);
    Facts {
        name: s(&m["title"]),
        year: released.get(..4).and_then(|y| y.parse().ok()).filter(|y| *y > 1870),
        language: s(&m["original_language"]).to_lowercase(),
        country: s(&m["country"]).to_lowercase(),
        network: s(&m["network"]),
        status: status(&s(&m["status"])).into(),
        genres: text::genre_list(list(&m["genres"]).filter_map(Value::as_str)),
        overview: String::new(),
        poster: poster(&m["poster"]),
        runtime: s(&m["runtime"]).trim_end_matches('m').parse().ok(),
        rating: ["simkl", "imdb", "mal"].iter().find_map(|k| m["ratings"][k]["rating"].as_f64()).map(|r| (r * 10.0) as i64),
        imdb: m["ratings"]["imdb"]["rating"].as_f64().map(|r| (r * 10.0).round() as i64).filter(|r| *r > 0),
        ..Facts::default()
    }
}

/// Reads one calendar file: a month of television, anime or films.
pub fn read(file: &Value, anime: bool, films: bool) -> Vec<Found> {
    let zone = TimeZone::get(if anime { "Asia/Tokyo" } else { "America/New_York" }).unwrap_or(TimeZone::UTC);
    let mut out: Vec<Found> = vec![];
    let mut place = std::collections::HashMap::new();
    for e in list(&file["calendar"]) {
        let id = s(&e["simkl_id"]);
        let m = &file["metadata"][&id];
        let movie = films || s(&m["anime_type"]) == "movie";
        let at = moment(&e["date"]);
        if id.is_empty() || at.is_none() || !m.is_object() {
            continue;
        }
        let known = e["has_time"] == true;
        // Without a time, the moment given is midnight where the day begins.
        let on = at.map(|t| day::of_moment(t, &zone));
        let at = at.filter(|_| known);
        let i = *place.entry(id.clone()).or_insert_with(|| {
            let mut refs = refs(&m["ids"]);
            if refs.iter().all(|r| r.0 != "simkl") {
                refs.push(("simkl", id));
            }
            out.push(Found { movie, refs, source: source::SIMKL, facts: Some(facts(m)), ..Default::default() });
            out.len() - 1
        });
        if movie {
            // Film days are given without saying where they apply.
            out[i].releases = on.map(|day| Release { region: String::new(), kind: 0, day }).into_iter().collect();
            continue;
        }
        let ep = &e["episode"];
        let Some(number) = n(&ep["episode"]) else { continue };
        out[i].airings.push(Airing {
            // Each season of an anime is a title of its own here, numbered from one, so the season isn't known.
            season: n(&ep["season"]).unwrap_or(-1),
            number,
            day: on.filter(|_| !known),
            at,
            finale: match n(&e["finale_type"]) {
                Some(1) => 1,
                Some(2) => 2,
                Some(3) => 3,
                _ => 0,
            },
            name: Some(s(&ep["title"])).filter(|t| !t.starts_with("Episode ")).unwrap_or_default(),
            runtime: n(&ep["runtime"]),
            rating: None,
        });
    }
    out
}

impl App {
    /// One month's file. None when there isn't one, as for months far ahead.
    pub async fn simkl_file(&self, month: i64, kind: &str) -> Res<Option<Value>> {
        let url = format!("{FILES}/{}/{}/{kind}.json", month.div_euclid(12), month.rem_euclid(12) + 1);
        let r = ask(&self.paces.simkl, "Simkl", || self.net.trusted().get(&url)).await?;
        if r.status() == 404 {
            return Ok(None);
        }
        let body = r.bytes().await.map_err(|e| Fail::new(502, "Simkl's calendar broke off half-way.").detail(e.without_url()))?;
        // Several megabytes, which would keep everyone else waiting if it were read here.
        let read = tokio::task::spawn_blocking(move || serde_json::from_slice(&body).map_err(|e| e.to_string())).await;
        let bad = |e: String| Fail::new(502, "Simkl's calendar couldn't be read.").detail(e);
        read.map_err(|e| bad(e.to_string()))?.map(Some).map_err(bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn days_and_times_are_told_apart() {
        let file = json!({
            "calendar": [
                {"simkl_id": 7, "date": "2026-12-01T05:00:00Z", "has_time": false, "finale_type": 2, "episode": {"season": 2, "episode": 8, "title": "End"}},
                {"simkl_id": 7, "date": "2026-12-02T01:30:00Z", "has_time": true, "finale_type": null, "episode": {"season": 3, "episode": 1, "title": "Episode 1"}},
                {"simkl_id": 9, "date": "2026-12-01T05:00:00Z", "has_time": false}
            ],
            "metadata": {"7": {"title": "Seven", "ids": {"simkl_id": 7, "tmdb": "70"}, "genres": ["Sci-Fi & Fantasy"], "runtime": "45m", "poster": "7/7"}}
        });
        let f = read(&file, false, false);
        assert_eq!(f.len(), 1, "one without a description says too little to keep");
        assert_eq!(f[0].refs, [("tmdb", "70".to_string()), ("simkl", "7".to_string())]);
        assert_eq!((f[0].airings[0].day, f[0].airings[0].at, f[0].airings[0].finale), (day::parse("2026-12-01"), None, 2));
        assert_eq!((f[0].airings[1].day, f[0].airings[1].at.is_some(), f[0].airings[1].name.as_str()), (None, true, ""));
        let x = f[0].facts.as_ref().unwrap();
        assert_eq!((x.genres.as_str(), x.runtime), ("|fantasy|science-fiction|", Some(45)));
    }

    #[test]
    fn an_anime_film_is_a_film_and_an_anime_season_is_unknown() {
        let file = json!({
            "calendar": [
                {"simkl_id": 1, "date": "2026-11-30T15:00:00Z", "has_time": false, "episode": {"episode": 5}},
                {"simkl_id": 2, "date": "2026-11-30T15:00:00Z", "has_time": false, "episode": {"episode": 1}}
            ],
            "metadata": {"1": {"title": "A", "anime_type": "tv", "ids": {}}, "2": {"title": "B", "anime_type": "movie", "ids": {}}}
        });
        let f = read(&file, true, false);
        assert_eq!((f[0].airings[0].season, f[0].airings[0].day), (-1, day::parse("2026-12-01")));
        assert!(f[1].movie && f[1].airings.is_empty() && f[1].releases.len() == 1);
    }
}
