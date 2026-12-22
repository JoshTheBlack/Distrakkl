//! Finding out which linked services know a show. One that doesn't will never say it was watched,
//! and a count that stays at zero for that reason would look like nobody watched anything.

use crate::{
    App,
    error::{Fail, Res},
    ids::now,
    links::Service,
    sources::{ask, json},
};
use distrakkl_store::{Stmt, vals};
use std::collections::HashSet;

/// How long "it isn't there" holds before the service is asked again.
const AGAIN: i64 = 86_400;

/// What Simkl calls a show, from the page it sends the question on to.
fn from_page(address: &str) -> Option<String> {
    let rest = address.split_once("simkl.com/")?.1;
    let (kind, rest) = rest.split_once('/')?;
    let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (matches!(kind, "tv" | "anime") && !id.is_empty()).then_some(id)
}

impl App {
    /// Asks linked services about shows on people's lists that they haven't mentioned themselves.
    pub async fn find_listings(&self) -> Res<String> {
        let sql = "SELECT DISTINCT t.title, l.service FROM tracked t JOIN link l ON l.person = t.person AND l.service IN ('trakt', 'simkl')
            WHERE t.state <> 'dismissed' AND NOT EXISTS (SELECT 1 FROM title_ref r WHERE r.title = t.title AND r.source = l.service)
            AND NOT EXISTS (SELECT 1 FROM absent a WHERE a.title = t.title AND a.service = l.service AND a.at > ?)
            ORDER BY l.service, t.title LIMIT 100";
        let rows = self.db.rows(sql, &vals![now() - AGAIN]).await?;
        if rows.is_empty() {
            return Ok("Nothing to do".into());
        }
        let ids: Vec<i64> = rows.iter().map(|r| r.int(0)).collect();
        let refs =
            self.about("SELECT title, source, ref FROM title_ref WHERE title IN ({}) AND source IN ('tmdb', 'imdb', 'tvdb')", &ids).await?;
        let mut found = 0;
        for r in &rows {
            let (title, service) = (r.int(0), r.text(1));
            let mut there = None;
            for x in refs.iter().filter(|x| x.int(0) == title) {
                there = match Service::parse(service) {
                    Some(Service::Trakt) => self.at_trakt(x.text(1), x.text(2)).await?,
                    _ => self.at_simkl(x.text(1), x.text(2)).await?,
                };
                if there.is_some() {
                    break;
                }
            }
            let known = match &there {
                Some(id) => {
                    // The service may have it as another title of ours, and then it still says nothing about this one.
                    let wanted = HashSet::from([(if service == "trakt" { "trakt" } else { "simkl" }, false, id.clone())]);
                    self.known(&wanted).await?.values().next().copied()
                }
                None => None,
            };
            let step = match there {
                Some(id) if known.is_none() => {
                    found += 1;
                    Stmt::new("INSERT INTO title_ref (source, movie, ref, title) VALUES (?, ?, ?, ?)", vals![service, 0, id, title])
                }
                _ => Stmt::new(
                    self.db.dialect().upsert("absent", &["service", "title"], &["service", "title", "at"], 1),
                    vals![service, title, now()],
                ),
            };
            self.db.run(step).await?;
        }
        Ok(format!("Found {found} of {} shows", rows.len()))
    }

    async fn at_trakt(&self, source: &str, id: &str) -> Res<Option<String>> {
        let all = json(self.trakt(&format!("search/{source}/{id}"), &[("type", "show")], None).await?, "Trakt").await?;
        // An exact match or nothing: a wrong number would count someone else's show.
        let same = |v: &serde_json::Value| v.as_str().map_or(v.to_string(), Into::into) == id;
        let hit = all.as_array().into_iter().flatten().find(|x| x["type"] == "show" && same(&x["show"]["ids"][source]));
        Ok(hit.and_then(|x| x["show"]["ids"]["trakt"].as_i64()).map(|n| n.to_string()))
    }

    async fn at_simkl(&self, source: &str, id: &str) -> Res<Option<String>> {
        let client = self.setting("simkl_client_id").ok_or_else(|| Fail::new(424, "Simkl isn't set up here."))?;
        let mut query = vec![
            ("to", "simkl"),
            (source, id),
            ("client_id", &client),
            ("app-name", "distrakkl"),
            ("app-version", env!("CARGO_PKG_VERSION")),
        ];
        if source == "tmdb" {
            query.push(("type", "tv"));
        }
        let r = ask(&self.paces.simkl, "Simkl", || self.net.trusted().get("https://api.simkl.com/redirect").query(&query)).await?;
        Ok(r.headers().get("location").and_then(|v| v.to_str().ok()).and_then(from_page))
    }
}

#[cfg(test)]
mod tests {
    use super::from_page;

    #[test]
    fn only_a_page_about_a_show_gives_a_number() {
        assert_eq!(from_page("https://simkl.com/tv/12345/some-show").as_deref(), Some("12345"));
        assert_eq!(from_page("https://simkl.com/anime/7").as_deref(), Some("7"));
        assert_eq!(from_page("https://simkl.com/movies/12345/a-film"), None);
        assert_eq!(from_page("https://simkl.com/search/?q=x"), None);
        assert_eq!(from_page(""), None);
    }
}
