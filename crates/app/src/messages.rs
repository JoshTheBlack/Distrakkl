//! How a title looks in Discord and in Slack: the facts and the picture its card has here.
//!
//! Only shapes are made here, from what is handed in, so that they can be tried without sending.

use crate::{calendar::Card, names, titles::elsewhere};
use distrakkl_rules::day;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

/// Everything a message says.
pub struct Message<'a> {
    /// What happened, in a sentence.
    pub text: &'a str,
    /// What the edge of the message is coloured with.
    pub color: u32,
    pub card: &'a Card,
    /// The title's page here.
    pub link: &'a str,
    /// Where the network's logo is, as a PNG.
    pub logo: Option<String>,
    pub zone: &'a TimeZone,
    pub at: i64,
}

fn score(n: i64) -> String {
    format!("{}.{}", n / 10, n % 10)
}

fn short(s: &str, most: usize) -> String {
    if s.chars().count() <= most {
        return s.into();
    }
    let cut: String = s.chars().take(most - 1).collect();
    // At the end of a word, unless there is hardly any end to be found.
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |c| c.0);
    format!("{}…", cut.trim_end_matches([' ', ',', '.']))
}

impl Message<'_> {
    fn name(&self) -> String {
        self.card.year.map_or(self.card.name.clone(), |y| format!("{} ({y})", self.card.name))
    }

    /// What is on the card, a name and a value at a time. No more than Slack takes, which is ten.
    fn facts(&self) -> Vec<(&'static str, String)> {
        let c = self.card;
        let mut out = vec![];
        let mut add = |name, value: String| {
            if !value.is_empty() {
                out.push((name, value));
            }
        };
        if let Some(d) = self.day() {
            let time = c.at.and_then(|t| jiff::Timestamp::from_second(t).ok());
            let time = time.map(|t| self.zone.to_datetime(t).strftime(" · %H:%M").to_string()).unwrap_or_default();
            let name = if c.movie { "Release" } else { "On" };
            add(name, format!("{}{time}", day::date(d).strftime("%A, %-d %B %Y")));
            add(
                if c.movie { "How" } else { "Episode" },
                [Some(c.code()), c.occasion().map(Into::into)].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            );
        }
        if let Some(s) = c.in_season.as_ref().filter(|s| s.episodes > 0) {
            let mut parts = vec![format!("{} episode{}", s.episodes, if s.episodes == 1 { "" } else { "s" })];
            parts.extend(s.latest.map(|d| format!("latest {}", day::date(d).strftime("%-d %b %Y"))));
            parts.extend(s.next.map(|d| format!("next {}", day::date(d).strftime("%-d %b %Y"))));
            add("Season", parts.join(" · "));
        }
        add("Length", c.runtime.filter(|m| *m > 0).map(|m| format!("{m} minutes")).unwrap_or_default());
        let rating = |name, r: Option<i64>| r.filter(|r| *r > 0).map(|r| format!("{name} {}", score(r)));
        add("Rating", [rating("TMDB", c.rating), rating("IMDb", c.imdb)].into_iter().flatten().collect::<Vec<_>>().join(" · "));
        add("Age rating", c.age.to_uppercase());
        add("Country", names::of(names::COUNTRIES, &c.country).into());
        add("Language", names::of(names::LANGUAGES, &c.language).into());
        add("Genres", c.genres.iter().map(|g| names::genre(g)).collect::<Vec<_>>().join(", "));
        out
    }

    /// A title nobody has a date for yet has none.
    fn day(&self) -> Option<i64> {
        Some(self.card.day).filter(|d| *d > 0)
    }

    /// Its pages elsewhere, each as a name and an address.
    fn links(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.card.links.iter().map(|l| (elsewhere(&l.service, false, "").map_or("Link", |s| s.0), l.address.as_str()))
    }

    /// Discord refuses a whole message over one picture address it doesn't like, so it can do without.
    pub fn discord(&self, pictures: bool) -> Value {
        let mut fields: Vec<Value> =
            self.facts().into_iter().map(|(n, v)| json!({"name": n, "value": plain(&short(&v, 500)), "inline": n != "Genres"})).collect();
        let links: Vec<_> = self.links().map(|(n, a)| format!("[{n}]({a})")).collect();
        if !links.is_empty() {
            fields.push(json!({"name": "More", "value": links.join(" · "), "inline": false}));
        }
        let mut embed = json!({
            "author": {"name": short(self.text, 250)},
            "title": plain(&short(&self.name(), 200)),
            "url": self.link,
            "description": plain(&short(&self.card.overview, 600)),
            "color": self.color,
            "fields": fields,
        });
        if let Ok(at) = jiff::Timestamp::from_second(self.at) {
            embed["timestamp"] = json!(at.to_string());
        }
        if !self.card.network.is_empty() {
            embed["footer"] = json!({"text": short(&self.card.network, 200)});
        }
        if pictures {
            if let Some(p) = &self.card.picture {
                embed["image"] = json!({"url": p});
            }
            if let (Some(l), false) = (&self.logo, self.card.network.is_empty()) {
                embed["footer"]["icon_url"] = json!(l);
            }
        }
        // A title could be called @everyone, and Discord would call everyone.
        json!({"embeds": [embed], "allowed_mentions": {"parse": []}})
    }

    /// The same for Slack, which refuses a message when it can't fetch a picture in it.
    pub fn slack(&self, pictures: bool) -> Value {
        let c = self.card;
        let mut about = format!("*<{}|{}>*", self.link, safe(&short(&self.name(), 200)));
        if !c.overview.is_empty() {
            about = format!("{about}\n{}", safe(&short(&c.overview, 600)));
        }
        let mut top = json!({"type": "section", "text": {"type": "mrkdwn", "text": about}});
        if let (Some(p), true) = (&c.picture, pictures) {
            top["accessory"] = json!({"type": "image", "image_url": p, "alt_text": short(&c.name, 200)});
        }
        let mut blocks = vec![top];
        let facts: Vec<Value> =
            self.facts().iter().map(|(n, v)| json!({"type": "mrkdwn", "text": format!("*{n}*\n{}", safe(&short(v, 500)))})).collect();
        if !facts.is_empty() {
            blocks.push(json!({"type": "section", "fields": facts}));
        }
        let mut last = vec![];
        if let (Some(l), true, false) = (&self.logo, pictures, c.network.is_empty()) {
            last.push(json!({"type": "image", "image_url": l, "alt_text": short(&c.network, 200)}));
        }
        let mut words: Vec<String> = vec![];
        if !c.network.is_empty() {
            words.push(safe(&short(&c.network, 200)));
        }
        words.extend(self.links().map(|(n, a)| format!("<{}|{n}>", safe(a))));
        if !words.is_empty() {
            last.push(json!({"type": "mrkdwn", "text": words.join(" · ")}));
            blocks.push(json!({"type": "context", "elements": last}));
        }
        json!({
            "text": safe(self.text),
            "unfurl_links": false,
            "attachments": [{"color": format!("#{:06x}", self.color), "blocks": blocks}],
        })
    }
}

/// Text that Discord shows as it is: M*A*S*H isn't half in italics.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\*_~`|[]<>#".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Text that can't become a link or a call for everyone in Slack.
fn safe(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{InSeason, Link};

    fn example() -> Card {
        Card {
            name: "M*A*S*H <!channel>".into(),
            year: Some(2027),
            network: "Apple TV+".into(),
            country: "us".into(),
            genres: vec!["science-fiction".into(), "drama".into()],
            overview: "Many words ".repeat(200),
            picture: Some("https://pictures.example/p.jpg".into()),
            day: 20_820,
            season: 2,
            first: 1,
            last: 1,
            episodes: 1,
            runtime: Some(45),
            rating: Some(81),
            age: "tv-ma".into(),
            language: "en".into(),
            in_season: Some(InSeason { episodes: 10, latest: None, next: Some(20_827) }),
            links: vec![Link { service: "trakt".into(), address: "https://trakt.tv/shows/1".into() }],
            ..Card::default()
        }
    }

    static UTC: TimeZone = TimeZone::UTC;

    fn message(card: &Card) -> Message<'_> {
        let logo = Some("https://pictures.example/l.png".into());
        Message {
            text: "Sam is watching <!channel>",
            color: 0x00_ff_01,
            card,
            link: "https://a.example/title/1",
            logo,
            zone: &UTC,
            at: 1_800_000_000,
        }
    }

    #[test]
    fn discord_gets_what_the_card_shows() {
        let card = example();
        let v = message(&card).discord(true);
        let e = &v["embeds"][0];
        assert_eq!(e["title"], "M\\*A\\*S\\*H \\<!channel\\> (2027)");
        assert_eq!(e["image"]["url"], "https://pictures.example/p.jpg");
        assert_eq!(e["footer"], json!({"text": "Apple TV+", "icon_url": "https://pictures.example/l.png"}));
        assert!(e["description"].as_str().unwrap().ends_with('…'));
        let names: Vec<_> = e["fields"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["On", "Episode", "Season", "Length", "Rating", "Age rating", "Country", "Language", "Genres", "More"]);
        assert!(!message(&card).discord(false).to_string().contains("pictures.example"));
    }

    #[test]
    fn slack_gets_the_same_and_nobody_is_called() {
        let card = example();
        let v = message(&card).slack(true);
        // With pictures there is also their description, which Slack takes as plain text.
        assert!(!message(&card).slack(false).to_string().contains("<!"));
        let blocks = v["attachments"][0]["blocks"].as_array().unwrap();
        assert_eq!(v["attachments"][0]["color"], "#00ff01");
        assert_eq!(blocks[0]["accessory"]["image_url"], "https://pictures.example/p.jpg");
        assert!(blocks[1]["fields"].as_array().unwrap().len() <= 10);
        assert!(!message(&card).slack(false).to_string().contains("pictures.example"));
    }

    #[test]
    fn a_title_nobody_knows_much_of_still_makes_a_message() {
        let card = Card { name: "Later".into(), ..Card::default() };
        let m = Message { logo: None, ..message(&card) };
        assert_eq!(m.discord(true)["embeds"][0]["fields"], json!([]));
        assert_eq!(m.slack(true)["attachments"][0]["blocks"].as_array().unwrap().len(), 1);
    }
}
