//! Choosing which titles to see.
//!
//! A filter is written the way it appears in a page's address, so a filtered page can be
//! bookmarked, shared, saved as a view, subscribed to and asked for through the API:
//!
//! ```text
//! language=en,ja&genre=-news,-talk-show&poster=yes
//! ```
//!
//! For each kind of fact, plain values mean "only these" and values with a minus "never these".

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Stands for a title that has no value for this fact.
pub const UNKNOWN: &str = "unknown";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub only: BTreeSet<String>,
    pub never: BTreeSet<String>,
}

impl Rule {
    fn add(&mut self, list: &str) {
        for v in list.split(',').map(str::trim).filter(|v| !v.is_empty()) {
            let (set, v) = v.strip_prefix('-').map_or((&mut self.only, v), |v| (&mut self.never, v));
            // Enough for any real filter, and it keeps a hostile address from growing without end.
            if set.len() < 300 && v.len() <= 100 {
                set.insert(v.to_lowercase());
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.only.is_empty() && self.never.is_empty()
    }

    fn allows<'a>(&self, values: impl Iterator<Item = &'a str> + Clone) -> bool {
        if self.is_empty() {
            return true;
        }
        let has = |set: &BTreeSet<String>| {
            let mut values = values.clone().filter(|v| !v.is_empty()).peekable();
            if values.peek().is_none() { set.contains(UNKNOWN) } else { values.any(|v| set.contains(v)) }
        };
        !has(&self.never) && (self.only.is_empty() || has(&self.only))
    }

    fn write(&self) -> String {
        self.only.iter().cloned().chain(self.never.iter().map(|v| format!("-{v}"))).collect::<Vec<_>>().join(",")
    }
}

/// The services that list titles, by the bit each has in `Facts::services`.
pub const SERVICES: [&str; 3] = ["tmdb", "simkl", "trakt"];

pub fn service_names(bits: i64) -> impl Iterator<Item = &'static str> + Clone {
    SERVICES.into_iter().enumerate().filter(move |(i, _)| bits & (1 << i) != 0).map(|(_, name)| name)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub genre: Rule,
    pub language: Rule,
    pub country: Rule,
    pub network: Rule,
    /// Whether it goes on: returning, ended and so on.
    pub status: Rule,
    /// The American age rating, such as tv-ma or pg-13.
    pub age: Rule,
    /// What kind of show it is: scripted, miniseries, reality and so on.
    pub form: Rule,
    pub keyword: Rule,
    /// Which services list it.
    pub service: Rule,
    /// The countries whose release dates count, for films.
    pub market: Rule,
    /// How a film is released: cinema, digital and so on.
    pub release: Rule,
    /// Leave out titles nobody has a poster for.
    pub poster: bool,
    /// Leave out films hardly anyone has heard of.
    pub known: bool,
    /// Leave out titles missing two of country, language and poster.
    pub whole: bool,
    /// Leave out titles only one service lists.
    pub shared: bool,
    /// Leave out shows that only TMDB lists and that have no network.
    pub placed: bool,
}

/// What a filter looks at. Text is lower case.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    pub movie: bool,
    /// `|crime|drama|`
    pub genres: &'a str,
    pub language: &'a str,
    pub country: &'a str,
    pub network: &'a str,
    pub status: &'a str,
    pub age: &'a str,
    pub form: &'a str,
    /// Written like genres.
    pub keywords: &'a str,
    /// A bit for each of `SERVICES`.
    pub services: i64,
    pub poster: bool,
    /// A film hardly anyone has heard of.
    pub obscure: bool,
    /// Whether it has been described in full. Until then, what isn't known about it says nothing.
    pub described: bool,
}

/// Why a title was left out, for telling people what a filter hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    Genre,
    Language,
    Country,
    Network,
    Status,
    Age,
    Form,
    Keyword,
    Service,
    Poster,
    Popularity,
    Incomplete,
    Single,
    Unplaced,
}

impl Why {
    pub fn words(self) -> &'static str {
        match self {
            Self::Genre => "genre",
            Self::Language => "language",
            Self::Country => "country",
            Self::Network => "network",
            Self::Status => "status",
            Self::Age => "age rating",
            Self::Form => "kind of show",
            Self::Keyword => "keyword",
            Self::Service => "service",
            Self::Poster => "missing poster",
            Self::Popularity => "popularity",
            Self::Incomplete => "missing facts",
            Self::Single => "being on one service only",
            Self::Unplaced => "missing network",
        }
    }
}

impl Filter {
    /// What a new person starts with, until they say which languages they watch.
    pub fn starting() -> Self {
        let mut f = Self { poster: true, known: true, ..Self::default() };
        f.genre.add("-news,-talk-show,-reality,-soap,-game-show,-sport,-award-show");
        f
    }

    /// Every rule by its name in an address.
    pub fn rules(&self) -> [(&'static str, &Rule); 11] {
        [
            ("genre", &self.genre),
            ("language", &self.language),
            ("country", &self.country),
            ("network", &self.network),
            ("status", &self.status),
            ("age", &self.age),
            ("form", &self.form),
            ("keyword", &self.keyword),
            ("service", &self.service),
            ("market", &self.market),
            ("release", &self.release),
        ]
    }

    pub fn rule_mut(&mut self, name: &str) -> Option<&mut Rule> {
        Some(match name {
            "genre" => &mut self.genre,
            "language" => &mut self.language,
            "country" => &mut self.country,
            "network" => &mut self.network,
            "status" => &mut self.status,
            "age" => &mut self.age,
            "form" => &mut self.form,
            "keyword" => &mut self.keyword,
            "service" => &mut self.service,
            "market" => &mut self.market,
            "release" => &mut self.release,
            _ => return None,
        })
    }

    fn switches(&self) -> [(&'static str, bool); 5] {
        [("poster", self.poster), ("known", self.known), ("whole", self.whole), ("shared", self.shared), ("placed", self.placed)]
    }

    /// Takes the parts it knows from an address and leaves the rest for the page.
    pub fn parse<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut f = Self::default();
        for (name, value) in pairs {
            let on = value == "yes";
            match name {
                "poster" => f.poster = on,
                "known" => f.known = on,
                "whole" => f.whole = on,
                "shared" => f.shared = on,
                "placed" => f.placed = on,
                _ => {
                    if let Some(r) = f.rule_mut(name) {
                        r.add(value);
                    }
                }
            }
        }
        f
    }

    /// The same filter as name and value pairs, always in the same order.
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        let rules = self.rules().into_iter().filter(|(_, r)| !r.is_empty()).map(|(n, r)| (n, r.write()));
        rules.chain(self.switches().into_iter().filter(|s| s.1).map(|s| (s.0, "yes".into()))).collect()
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `None` when the title is shown.
    pub fn hides(&self, f: &Facts) -> Option<Why> {
        let one = std::iter::once::<&str>;
        // Only a full description says these, so a title still waiting for one gets the benefit of the doubt.
        let told = |r: &Rule, value: &str| (value.is_empty() && !f.described) || r.allows(value.split('|'));
        let missing = [f.language.is_empty(), f.country.is_empty(), !f.poster].into_iter().filter(|m| *m).count();
        let checks = [
            (self.genre.allows(f.genres.split('|')), Why::Genre),
            (self.language.allows(one(f.language)), Why::Language),
            (self.country.allows(one(f.country)), Why::Country),
            (self.network.allows(one(f.network)), Why::Network),
            (told(&self.status, f.status), Why::Status),
            (told(&self.age, f.age), Why::Age),
            (f.movie || told(&self.form, f.form), Why::Form),
            (told(&self.keyword, f.keywords), Why::Keyword),
            (self.service.allows(service_names(f.services)), Why::Service),
            (!self.poster || f.poster, Why::Poster),
            (!self.known || !f.obscure, Why::Popularity),
            (!self.whole || missing < 2, Why::Incomplete),
            (!self.shared || f.services.count_ones() != 1, Why::Single),
            (!self.placed || f.movie || !f.network.is_empty() || f.services != 1, Why::Unplaced),
        ];
        checks.into_iter().find(|c| !c.0).map(|c| c.1)
    }

    /// Whether a film's release in this country and form counts. The two are matched together, so
    /// asking for digital releases in Britain doesn't bring in digital ones from elsewhere.
    pub fn counts(&self, market: &str, release: &str) -> bool {
        let one = std::iter::once::<&str>;
        self.market.allows(one(market)) && self.release.allows(one(release))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRAMA: Facts =
        Facts { genres: "|crime|drama|", language: "en", country: "us", network: "hbo", poster: true, services: 3, ..EMPTY };
    const EMPTY: Facts = Facts {
        movie: false,
        genres: "",
        language: "",
        country: "",
        network: "",
        status: "",
        age: "",
        form: "",
        keywords: "",
        services: 0,
        poster: false,
        obscure: false,
        described: false,
    };

    fn f(s: &str) -> Filter {
        Filter::parse(s.split('&').filter_map(|p| p.split_once('=')))
    }

    #[test]
    fn only_and_never_work_together() {
        assert_eq!(f("").hides(&DRAMA), None);
        assert_eq!(f("genre=drama,comedy").hides(&DRAMA), None);
        assert_eq!(f("genre=comedy").hides(&DRAMA), Some(Why::Genre));
        assert_eq!(f("genre=drama,-crime").hides(&DRAMA), Some(Why::Genre), "never wins");
        assert_eq!(f("genre=drama&language=ja").hides(&DRAMA), Some(Why::Language));
        assert_eq!(f("genre=crim").hides(&DRAMA), Some(Why::Genre), "whole words only");
    }

    #[test]
    fn unknown_values_are_their_own_group() {
        let bare = Facts::default();
        assert_eq!(f("language=en").hides(&bare), Some(Why::Language));
        assert_eq!(f("language=en,unknown").hides(&bare), None);
        assert_eq!(f("language=-ja").hides(&bare), None);
        assert_eq!(f("language=-unknown").hides(&bare), Some(Why::Language));
        assert_eq!(f("genre=-unknown").hides(&bare), Some(Why::Genre));
        assert_eq!(f("poster=yes").hides(&bare), Some(Why::Poster));
    }

    #[test]
    fn little_known_films_can_stay_out() {
        let small = Facts { obscure: true, ..DRAMA };
        assert_eq!(f("known=yes").hides(&small), Some(Why::Popularity));
        assert_eq!(f("known=yes").hides(&DRAMA), None);
        assert_eq!(f("").hides(&small), None);
    }

    #[test]
    fn what_only_a_description_tells_is_not_held_against_a_title_without_one() {
        let waiting = Facts { described: false, ..DRAMA };
        let done = Facts { described: true, ..DRAMA };
        for rule in ["age=tv-ma", "form=scripted", "keyword=heist", "status=returning", "age=-unknown"] {
            assert_eq!(f(rule).hides(&waiting), None, "{rule}");
            assert!(f(rule).hides(&done).is_some(), "{rule}");
        }
        let rated = Facts { age: "tv-ma", keywords: "|heist|space|", ..waiting };
        assert_eq!(f("age=-tv-ma").hides(&rated), Some(Why::Age));
        assert_eq!(f("keyword=-heist").hides(&rated), Some(Why::Keyword));
        assert_eq!(f("form=scripted").hides(&Facts { movie: true, ..done }), None, "films have no such thing");
    }

    #[test]
    fn services_and_gaps_can_decide() {
        let only_tmdb = Facts { services: 1, network: "", ..DRAMA };
        assert_eq!(f("shared=yes").hides(&only_tmdb), Some(Why::Single));
        assert_eq!(f("shared=yes").hides(&DRAMA), None);
        assert_eq!(f("placed=yes").hides(&only_tmdb), Some(Why::Unplaced));
        assert_eq!(f("placed=yes").hides(&Facts { network: "hbo", ..only_tmdb }), None);
        assert_eq!(f("service=trakt").hides(&DRAMA), Some(Why::Service));
        assert_eq!(f("service=simkl,trakt").hides(&DRAMA), None);
        assert_eq!(f("whole=yes").hides(&Facts { country: "", poster: false, ..DRAMA }), Some(Why::Incomplete));
        assert_eq!(f("whole=yes").hides(&Facts { country: "", ..DRAMA }), None);
    }

    #[test]
    fn a_release_has_to_match_in_country_and_form() {
        let uk = f("market=gb&release=digital");
        assert!(uk.counts("gb", "digital"));
        assert!(!uk.counts("us", "digital") && !uk.counts("gb", "cinema"));
        assert!(f("").counts("us", "tv"));
    }

    #[test]
    fn the_starting_filter_drops_the_noise() {
        assert_eq!(Filter::starting().hides(&DRAMA), None);
        assert_eq!(Filter::starting().hides(&Facts { genres: "|comedy|talk-show|", ..DRAMA }), Some(Why::Genre));
    }

    #[test]
    fn a_filter_survives_being_written_out() {
        let a = f("poster=yes&genre=-news,drama&language=en,JA");
        let pairs = a.pairs();
        assert_eq!(pairs, [("genre", "drama,-news".to_string()), ("language", "en,ja".into()), ("poster", "yes".into())]);
        assert_eq!(Filter::parse(pairs.iter().map(|(n, v)| (*n, v.as_str()))), a);
    }
}
