//! Writing the posts people share, in their own layout, split to fit a message.
//!
//! A layout is a list of sections, and each section says how one of its lines is written. A line
//! is a pattern such as
//!
//! ```text
//! > {emoji}`{title} {season} ({watched}/{total}[, {day}])` {premiere}[ - {finale}]
//! ```
//!
//! `{name}` is filled in. A part in square brackets is left out when anything inside it has no
//! value. `{{`, `}}`, `[[` and `]]` stand for the character itself. That is the whole language:
//! a layout can only arrange values, so one shared by a stranger can do no harm.

use crate::{
    day,
    season::{Part, Shape},
    text::sort_key,
};
use serde::{Deserialize, Serialize};

/// Everything a line can mention.
pub const FIELDS: &[(&str, &str)] = &[
    ("emoji", "The emoji for its network"),
    ("title", "Its title"),
    ("season", "The season, as S03"),
    ("season_number", "The season, as 3"),
    ("watched", "Episodes you have seen"),
    ("total", "Episodes in the season"),
    ("day", "The weekday it airs, or b for a binge"),
    ("premiere", "The first episode's date"),
    ("finale", "The last episode's date; ?/? until it is known, and empty for a binge"),
    ("network", "Its network"),
    ("year", "The year of a film"),
    ("form", "The title with whatever counts it had when you gave it up"),
];

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub title: String,
    pub season: i64,
    pub network: String,
    pub year: Option<i64>,
    pub watched: i64,
    pub shape: Shape,
    /// How it read when it was given up, kept because its counts go on changing.
    pub form: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Title,
    Premiere,
    Network,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub part: Part,
    pub on: bool,
    pub heading: String,
    /// Written above each weekday's shows; empty means one plain list.
    #[serde(default)]
    pub by_day: String,
    pub line: String,
    pub sort: Sort,
    /// Keep the heading when there is nothing under it.
    pub when_empty: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Post {
    pub name: String,
    pub sections: Vec<Section>,
    /// Written last, with `{link}` for the address of the shared calendar. Left out without one.
    #[serde(default)]
    pub footer: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub posts: Vec<Post>,
}

impl Default for Layout {
    fn default() -> Self {
        let section = |part, heading: &str, line: &str, sort, when_empty| Section {
            part,
            on: true,
            heading: heading.into(),
            by_day: String::new(),
            line: line.into(),
            sort,
            when_empty,
        };
        let premiere = "> {emoji}`{title} {season} ({watched}/{total}[, {day}])` {premiere}[ - {finale}]";
        Self {
            posts: vec![
                Post {
                    name: "Announcement".into(),
                    sections: vec![
                        section(Part::New, "**New Shows**", premiere, Sort::Premiere, true),
                        section(Part::Returning, "**Returning**", premiere, Sort::Premiere, true),
                    ],
                    footer: "**Full calendar:** {link}".into(),
                },
                Post {
                    name: "Progress".into(),
                    sections: vec![
                        section(Part::Cleanup, "## **Cleanup**", "> {emoji}`{title} {season} ({watched}/{total})`", Sort::Title, true),
                        Section {
                            by_day: "*{day}*".into(),
                            ..section(
                                Part::Keepup,
                                "## **Keepup**",
                                "> {emoji}`{title} {season} ({watched}/{total})` {finale}",
                                Sort::Title,
                                true,
                            )
                        },
                        section(Part::Completed, "**Completed**", "> {emoji} ~~`{title} {season}`~~", Sort::Title, false),
                        section(Part::Abandoned, "**Abandoned**", "> {emoji} ~~`{form}`~~", Sort::Title, false),
                        section(Part::Movies, "**Movies**", "> ~~`{title}[ ({year})]`~~", Sort::Title, false),
                        Section {
                            on: false,
                            ..section(Part::ToWatch, "**Intend to watch**", "> `{title}[ ({year})]`", Sort::Title, false)
                        },
                    ],
                    footer: String::new(),
                },
            ],
        }
    }
}

// --- patterns ---

#[derive(Debug, PartialEq)]
enum Bit {
    Text(String),
    Field(String),
    Maybe(Vec<Bit>),
}

#[derive(Debug)]
pub struct Pattern(Vec<Bit>);

impl Pattern {
    pub fn parse(s: &str) -> Result<Self, String> {
        if s.len() > 500 {
            return Err("A pattern can be at most 500 characters long.".into());
        }
        let (mut out, mut inner, mut text) = (vec![], None::<Vec<Bit>>, String::new());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if "{}[]".contains(c) && chars.peek() == Some(&c) {
                chars.next();
                text.push(c);
                continue;
            }
            if !"{}[]".contains(c) {
                text.push(c);
                continue;
            }
            let here = inner.as_mut().unwrap_or(&mut out);
            if !text.is_empty() {
                here.push(Bit::Text(std::mem::take(&mut text)));
            }
            match c {
                '{' => {
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) if c.is_ascii_lowercase() || c == '_' => name.push(c),
                            _ => return Err(format!("\"{{{name}\" needs a closing }}.")),
                        }
                    }
                    if name != "link" && !FIELDS.iter().any(|f| f.0 == name) {
                        let known: Vec<_> = FIELDS.iter().map(|f| f.0).collect();
                        return Err(format!("There is no {{{name}}}. You can use {}.", known.join(", ")));
                    }
                    here.push(Bit::Field(name));
                }
                '[' if inner.is_some() => return Err("A part in square brackets can't contain another.".into()),
                '[' => inner = Some(vec![]),
                ']' => match inner.take() {
                    Some(bits) => out.push(Bit::Maybe(bits)),
                    None => return Err("There is a ] without a [ before it. Write ]] for the character itself.".into()),
                },
                _ => return Err("There is a } without a { before it. Write }} for the character itself.".into()),
            }
        }
        if inner.is_some() {
            return Err("A [ is never closed. Write [[ for the character itself.".into());
        }
        if !text.is_empty() {
            out.push(Bit::Text(text));
        }
        Ok(Self(out))
    }

    fn fill(&self, value: &dyn Fn(&str) -> Option<String>) -> String {
        fn part(bits: &[Bit], value: &dyn Fn(&str) -> Option<String>) -> Option<String> {
            bits.iter().try_fold(String::new(), |out, b| match b {
                Bit::Text(t) => Some(out + t),
                Bit::Field(f) => Some(out + &value(f)?),
                Bit::Maybe(_) => None,
            })
        }
        let mut out = String::new();
        for b in &self.0 {
            match b {
                Bit::Text(t) => out += t,
                Bit::Field(f) => out += &value(f).unwrap_or_default(),
                Bit::Maybe(bits) => out += &part(bits, value).unwrap_or_default(),
            }
        }
        out
    }
}

impl Layout {
    /// Every mistake in the layout, in words for whoever wrote it.
    pub fn check(&self) -> Result<(), String> {
        if self.posts.is_empty() || self.posts.len() > 5 || self.posts.iter().any(|p| p.sections.len() > 20) {
            return Err("A layout has one to five posts, each with up to 20 sections.".into());
        }
        for p in &self.posts {
            if p.name.chars().count() > 60 || p.name.contains(char::is_control) {
                return Err("A post's name can be at most 60 characters long.".into());
            }
            for s in &p.sections {
                if s.heading.len() > 200 {
                    return Err("A heading can be at most 200 characters long.".into());
                }
                for pattern in [&s.line, &s.by_day] {
                    Pattern::parse(pattern).map_err(|e| format!("{}, {}: {e}", p.name, s.part.label()))?;
                }
            }
            Pattern::parse(&p.footer).map_err(|e| format!("{}, last line: {e}", p.name))?;
        }
        Ok(())
    }
}

// --- writing ---

/// Titles come from outside, so they must not be able to notify anyone or break out of `code`.
fn tame(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_control() {
                ' '
            } else if c == '`' {
                '\''
            } else {
                c
            }
        })
        .collect();
    s.replace('@', "@\u{200b}").replace("<#", "<\u{200b}#")
}

/// How a season reads at the moment it is given up.
pub fn form(i: &Item, today: i64) -> String {
    let s = &i.shape;
    let name = format!("{} S{:02}", tame(&i.title), i.season);
    if s.episodes > 0 && i.watched >= s.episodes {
        return name;
    }
    let day = s.rhythm().filter(|_| !s.started(today)).map(|d| format!(", {d}")).unwrap_or_default();
    format!("{name} ({}/{}{day})", i.watched, s.episodes)
}

fn value(i: &Item, field: &str, emoji: &dyn Fn(&str) -> String, today: i64) -> Option<String> {
    let s = &i.shape;
    let or_unknown = |d: Option<i64>| Some(d.map_or("?/?".to_string(), day::short));
    match field {
        "emoji" => Some(emoji(&i.network)),
        "title" => Some(tame(&i.title)),
        "season" => Some(format!("S{:02}", i.season)),
        "season_number" => Some(i.season.to_string()),
        "watched" => Some(i.watched.to_string()),
        "total" => Some(s.episodes.to_string()),
        "day" => s.rhythm().map(String::from),
        "premiere" => or_unknown(s.first),
        "finale" if s.binge() => None,
        "finale" => or_unknown(s.last),
        "network" => Some(tame(&i.network)).filter(|n| !n.is_empty()),
        "year" => i.year.map(|y| y.to_string()),
        "form" => Some(i.form.as_deref().map_or_else(|| form(i, today), tame)),
        _ => None,
    }
}

struct Block {
    heading: String,
    /// The weekday a line belongs under, and the line.
    lines: Vec<(Option<String>, String)>,
}

/// One post, cut into messages of at most `limit` characters.
///
/// `items` holds each part's titles, in any order. `emoji` gives the emoji for a network.
pub fn write(
    post: &Post,
    items: &dyn Fn(Part) -> Vec<Item>,
    emoji: &dyn Fn(&str) -> String,
    link: Option<&str>,
    today: i64,
    limit: usize,
) -> Result<Vec<String>, String> {
    let mut blocks = vec![];
    for s in post.sections.iter().filter(|s| s.on) {
        let (line, by_day) = (Pattern::parse(&s.line)?, Pattern::parse(&s.by_day)?);
        let mut all = items(s.part);
        if all.is_empty() && !s.when_empty {
            continue;
        }
        let premiere = |i: &Item| i.shape.first.unwrap_or(i64::MAX);
        all.sort_by_cached_key(|i| {
            let (a, b) = match s.sort {
                Sort::Title => (0, String::new()),
                Sort::Premiere => (premiere(i), String::new()),
                Sort::Network => (0, sort_key(&i.network)),
            };
            (a, b, sort_key(&i.title), i.season)
        });
        let write = |i: &Item| line.fill(&|f| value(i, f, emoji, today));
        let lines = if s.by_day.is_empty() {
            all.iter().map(|i| (None, write(i))).collect()
        } else {
            // A show whose weekday isn't known still has to appear, so it goes last under a "?".
            let day_of = |i: &Item| i.shape.weekday.unwrap_or(7);
            let mut lines = vec![];
            for d in 0..8 {
                let name = day::WEEKDAYS.get(d).copied().unwrap_or("?");
                let head = by_day.fill(&|f| (f == "day").then(|| name.to_string()));
                lines.extend(all.iter().filter(|i| day_of(i) == d).map(|i| (Some(head.clone()), write(i))));
            }
            lines
        };
        blocks.push(Block { heading: s.heading.clone(), lines });
    }
    if let (Some(link), false) = (link, post.footer.is_empty()) {
        let footer = Pattern::parse(&post.footer)?.fill(&|f| (f == "link").then(|| link.to_string()));
        blocks.push(Block { heading: footer, lines: vec![] });
    }
    Ok(split(&blocks, limit))
}

/// How long Discord may consider a text to be.
///
/// It is counted in UTF-16 units, the larger of the usual ways to count. A server's own emoji is
/// typed as `:name:` but sent as `<:name:` and a 19-digit number, so each is counted at that
/// length: a message that turns out a little short is better than one that is refused.
pub fn length(s: &str) -> usize {
    let units: usize = s.chars().map(char::len_utf16).sum();
    let mut parts = s.split(':').skip(1).peekable();
    let mut emoji = 0;
    while let Some(p) = parts.next() {
        let name = p.len() >= 2 && p.len() <= 32 && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if name && parts.peek().is_some() {
            emoji += 1;
            parts.next();
        }
    }
    units + emoji * 21
}

fn split(blocks: &[Block], limit: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut now = String::new();
    for b in blocks {
        let mut day: Option<&String> = None;
        let mut pending = b.heading.clone();
        for (n, (on, line)) in b.lines.iter().enumerate() {
            if on.as_ref() != day
                && let Some(on) = on
            {
                pending = if pending.is_empty() { on.clone() } else { format!("{pending}\n{on}") };
            }
            day = on.as_ref();
            let gap = if now.is_empty() {
                ""
            } else if n == 0 {
                "\n\n"
            } else {
                "\n"
            };
            let lead = if pending.is_empty() { String::new() } else { format!("{pending}\n") };
            let next = format!("{gap}{lead}{line}");
            if !now.is_empty() && length(&now) + length(&next) > limit {
                out.push(std::mem::take(&mut now));
                // A section's first line takes its own heading along; later ones need a reminder.
                let mut head = if n == 0 || b.heading.is_empty() { b.heading.clone() } else { format!("{} (continued)", b.heading) };
                if let Some(on) = on {
                    head = if head.is_empty() { on.clone() } else { format!("{head}\n{on}") };
                }
                now = if head.is_empty() { line.clone() } else { format!("{head}\n{line}") };
            } else {
                now += &next;
            }
            pending.clear();
        }
        if b.lines.is_empty() {
            let gap = if now.is_empty() { "" } else { "\n\n" };
            if !now.is_empty() && length(&now) + length(&b.heading) + gap.len() > limit {
                out.push(std::mem::take(&mut now));
                now = b.heading.clone();
            } else {
                now += &format!("{gap}{}", b.heading);
            }
        }
    }
    if !now.is_empty() {
        out.push(now);
    }
    // Only a layout with an enormous line gets here; cutting it beats a message that can't be sent.
    out.into_iter().flat_map(|m| if length(&m) > limit { cut(&m, limit) } else { vec![m] }).collect()
}

fn cut(s: &str, limit: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for c in s.chars() {
        let last = out.last_mut().expect("starts with one");
        if length(last) + c.len_utf16() > limit.max(2) { out.push(c.into()) } else { last.push(c) }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const YEAR: &str = "2026-";

    fn on(md: &str) -> i64 {
        let (m, d) = md.split_once('/').unwrap();
        day::parse(&format!("{YEAR}{:02}-{:02}", m.parse::<i64>().unwrap(), d.parse::<i64>().unwrap())).unwrap()
    }

    /// `rhythm` and the dates are written as they appear in a post.
    fn show(title: &str, season: i64, network: &str, total: i64, rhythm: &str, first: &str, last: &str) -> Item {
        let first = on(first);
        let last = if rhythm == "b" { Some(first) } else { (!last.is_empty()).then(|| on(last)) };
        let weekday = day::WEEKDAYS.iter().position(|d| *d == rhythm);
        Item {
            title: title.into(),
            season,
            network: network.into(),
            shape: Shape { episodes: total, first: Some(first), last, weekday },
            ..Item::default()
        }
    }

    fn emoji(n: &str) -> String {
        match n {
            "Netflix" => ":_nf:",
            "MGM+" => ":s_mgm:",
            "Apple" => ":_at:",
            "Amazon" => ":_am:",
            "Hulu" => ":_hu:",
            _ => ":tv:",
        }
        .into()
    }

    fn july() -> (Vec<Item>, Vec<Item>) {
        let new = vec![
            show("Furious", 1, "Hulu", 8, "Mon", "7/27", "8/31"),
            show("TRINITY", 1, "Netflix", 12, "b", "7/15", ""),
            show("Ride or Die", 1, "Amazon", 8, "b", "7/15", ""),
            show("The Westies", 1, "MGM+", 8, "Sun", "7/12", "8/23"),
            show("President Curtis", 1, "AS", 13, "Sun", "7/26", ""),
        ];
        (new, vec![show("King of the Hill", 15, "Hulu", 10, "b", "7/20", ""), show("Silo", 3, "Apple", 10, "Fri", "7/3", "9/4")])
    }

    fn announcement(limit: usize) -> Vec<String> {
        let (new, returning) = july();
        let items = |p| match p {
            Part::New => new.clone(),
            Part::Returning => returning.clone(),
            _ => vec![],
        };
        write(&Layout::default().posts[0], &items, &emoji, None, on("7/1"), limit).unwrap()
    }

    #[test]
    fn the_announcement_reads_as_it_always_has() {
        let expected = "**New Shows**\n\
            > :s_mgm:`The Westies S01 (0/8, Sun)` 7/12 - 8/23\n\
            > :_am:`Ride or Die S01 (0/8, b)` 7/15\n\
            > :_nf:`TRINITY S01 (0/12, b)` 7/15\n\
            > :tv:`President Curtis S01 (0/13, Sun)` 7/26 - ?/?\n\
            > :_hu:`Furious S01 (0/8, Mon)` 7/27 - 8/31\n\
            \n\
            **Returning**\n\
            > :_at:`Silo S03 (0/10, Fri)` 7/3 - 9/4\n\
            > :_hu:`King of the Hill S15 (0/10, b)` 7/20";
        assert_eq!(announcement(2000), [expected]);
    }

    #[test]
    fn progress_reads_as_it_always_has() {
        let seen = |mut i: Item, n| {
            i.watched = n;
            i
        };
        let items = |p| match p {
            Part::Cleanup => vec![show("The Agency", 2, "", 10, "Fri", "6/1", "7/1")],
            Part::Keepup => vec![
                Item { title: "Mystery".into(), season: 1, ..Item::default() },
                seen(show("Silo", 3, "Apple", 10, "Fri", "7/3", "9/4"), 2),
                seen(show("The Audacity", 1, "", 8, "Sun", "5/28", "5/31"), 3),
                seen(show("Last Week Tonight", 13, "", 54, "Sun", "2/1", ""), 17),
            ],
            Part::Completed => vec![show("The Bear", 5, "Hulu", 8, "Thu", "1/1", "2/1")],
            Part::Abandoned => vec![Item { form: Some("Bel-Air S04 (0/6)".into()), ..Item::default() }],
            Part::Movies => vec![
                Item { title: "Heat".into(), year: Some(1995), ..Item::default() },
                Item { title: "A Short".into(), ..Item::default() },
            ],
            _ => vec![],
        };
        let out = write(&Layout::default().posts[1], &items, &emoji, None, on("7/10"), 2000).unwrap();
        let expected = "## **Cleanup**\n> :tv:`The Agency S02 (0/10)`\n\n\
            ## **Keepup**\n*Sun*\n> :tv:`The Audacity S01 (3/8)` 5/31\n> :tv:`Last Week Tonight S13 (17/54)` ?/?\n\
            *Fri*\n> :_at:`Silo S03 (2/10)` 9/4\n*?*\n> :tv:`Mystery S01 (0/0)` ?/?\n\n\
            **Completed**\n> :_hu: ~~`The Bear S05`~~\n\n\
            **Abandoned**\n> :tv: ~~`Bel-Air S04 (0/6)`~~\n\n\
            **Movies**\n> ~~`Heat (1995)`~~\n> ~~`A Short`~~";
        // "The Audacity" sorts under A and "A Short" under S.
        assert_eq!(out, [expected]);
    }

    #[test]
    fn an_empty_month_keeps_only_the_headings_that_say_something() {
        let none = |_| vec![];
        assert_eq!(write(&Layout::default().posts[1], &none, &emoji, None, 0, 2000).unwrap(), ["## **Cleanup**\n\n## **Keepup**"]);
        let with = write(&Layout::default().posts[0], &none, &emoji, Some("https://x.example/s/1"), 0, 2000).unwrap();
        assert!(with[0].ends_with("**Full calendar:** https://x.example/s/1"));
    }

    #[test]
    fn long_posts_split_between_shows_and_repeat_the_heading() {
        let whole = announcement(2000).remove(0);
        for limit in [120, 150, 200, 260, 400] {
            let parts = announcement(limit);
            assert!(parts.len() > 1);
            assert!(parts.iter().all(|p| length(p) <= limit), "{limit}: {parts:#?}");
            for line in whole.lines().filter(|l| l.starts_with('>')) {
                assert_eq!(parts.iter().flat_map(|p| p.lines()).filter(|l| *l == line).count(), 1, "{line}");
            }
            assert!(parts.iter().all(|p| p.starts_with("**")), "every message says what it is: {parts:#?}");
        }
        assert!(announcement(200)[1].starts_with("**New Shows** (continued)\n>"));
    }

    #[test]
    fn a_split_inside_a_weekday_repeats_the_day() {
        let items = |p| if p == Part::Keepup { (1..=9).map(|n| show("Show", n, "", 10, "Fri", "7/3", "9/4")).collect() } else { vec![] };
        let out = write(&Layout::default().posts[1], &items, &emoji, None, on("7/10"), 200).unwrap();
        assert!(out[1].starts_with("## **Keepup** (continued)\n*Fri*\n> "), "{out:#?}");
    }

    #[test]
    fn a_server_emoji_counts_at_its_full_length() {
        assert_eq!(length("plain"), 5);
        assert_eq!(length(":_nf:"), "<:_nf:1234567890123456789>".len());
        assert_eq!(length("Ends: 9:30"), 10);
        assert_eq!(length("🎬"), 2);
    }

    #[test]
    fn a_title_cannot_ping_or_break_the_layout() {
        let i = Item { title: "@everyone `x`\n# big <#123>".into(), ..Item::default() };
        let t = value(&i, "title", &emoji, 0).unwrap();
        assert!(!t.contains("@e") && !t.contains('`') && !t.contains('\n') && !t.contains("<#"), "{t}");
    }

    #[test]
    fn mistakes_in_a_pattern_are_explained() {
        for (pattern, says) in
            [("{titel}", "no {titel}"), ("{title", "closing"), ("[a[b]]c", "another"), ("a]", "without a ["), ("[a", "never closed")]
        {
            let e = Pattern::parse(pattern).unwrap_err();
            assert!(e.contains(says), "{pattern}: {e}");
        }
        assert_eq!(Pattern::parse("[[{title}]] {{x}}").unwrap().fill(&|_| Some("T".into())), "[T] {x}");
        assert_eq!(Layout::default().check(), Ok(()));
    }
}
