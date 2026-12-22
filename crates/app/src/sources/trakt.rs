//! Trakt. Never contacted unless an administrator has entered a client ID.

use super::{ask, json, list, moment, n, s};
use crate::{
    App,
    error::{Fail, Res},
    facts::{source, status},
    titles::{Airing, Facts, Found},
};
use distrakkl_rules::{day, text};
use serde_json::Value;
use std::collections::HashMap;

pub const API: &str = "https://api.trakt.tv";

pub fn refs(ids: &Value) -> Vec<(&'static str, String)> {
    ["tmdb", "trakt", "tvdb", "imdb"].into_iter().map(|k| (k, s(&ids[k]))).filter(|r| !r.1.is_empty() && r.1 != "0").collect()
}

pub fn facts(t: &Value) -> Facts {
    let image = s(&t["images"]["poster"][0]);
    Facts {
        name: s(&t["title"]),
        year: n(&t["year"]),
        language: s(&t["language"]).to_lowercase(),
        country: s(&t["country"]).to_lowercase(),
        network: s(&t["network"]),
        status: status(&s(&t["status"])).into(),
        genres: text::genre_list(list(&t["genres"]).filter_map(Value::as_str)),
        overview: s(&t["overview"]),
        poster: if image.is_empty() || image.starts_with("http") { image } else { format!("https://{image}") },
        runtime: n(&t["runtime"]),
        rating: t["rating"].as_f64().filter(|_| n(&t["votes"]).unwrap_or(0) > 4).map(|r| (r * 10.0).round() as i64),
        age: Some(s(&t["certification"]).to_lowercase()).filter(|a| a != "nr").unwrap_or_default(),
        ..Facts::default()
    }
}

/// Reads a stretch of Trakt's calendar.
fn read(items: &[Value]) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    let mut place = HashMap::new();
    for e in items {
        let (show, ep) = (&e["show"], &e["episode"]);
        let refs = refs(&show["ids"]);
        let (Some(at), Some(season), Some(number)) = (moment(&e["first_aired"]), n(&ep["season"]), n(&ep["number"])) else { continue };
        if refs.is_empty() {
            continue;
        }
        let i = *place.entry(s(&show["ids"]["trakt"])).or_insert_with(|| {
            out.push(Found { refs, source: source::TRAKT, facts: Some(facts(show)), ..Default::default() });
            out.len() - 1
        });
        out[i].airings.push(Airing {
            season,
            number,
            day: None,
            at: Some(at),
            finale: match s(&ep["episode_type"]).as_str() {
                "mid_season_finale" => 1,
                "season_finale" => 2,
                "series_finale" => 3,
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
    pub fn trakt_id(&self) -> Res<String> {
        self.setting("trakt_client_id").ok_or_else(|| Fail::new(424, "Trakt isn't set up here."))
    }

    /// A request to Trakt, for the app itself or in a person's name.
    pub async fn trakt(&self, path: &str, query: &[(&str, &str)], login: Option<&str>) -> Res<reqwest::Response> {
        let id = self.trakt_id()?;
        ask(&self.paces.trakt, "Trakt", || {
            let r =
                self.net.trusted().get(format!("{API}/{path}")).query(query).header("trakt-api-version", "2").header("trakt-api-key", &id);
            if let Some(t) = login { r.bearer_auth(t) } else { r }
        })
        .await
    }

    /// The calendar for a week, which is as much as Trakt gives reliably at once.
    pub async fn trakt_week(&self, from: i64) -> Res<Vec<Found>> {
        let path = format!("calendars/all/shows/{}/7", day::date(from));
        let mut all = vec![];
        for page in 1..=50 {
            let r = self.trakt(&path, &[("extended", "full"), ("limit", "250"), ("page", &page.to_string())], None).await?;
            let pages = r.headers().get("x-pagination-page-count").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(1);
            all.extend(json(r, "Trakt").await?.as_array().cloned().unwrap_or_default());
            if page >= pages {
                break;
            }
        }
        Ok(read(&all))
    }
}
