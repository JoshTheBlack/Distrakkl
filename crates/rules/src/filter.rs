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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub genre: Rule,
    pub language: Rule,
    pub country: Rule,
    pub network: Rule,
    /// Leave out titles nobody has a poster for.
    pub poster: bool,
    /// Leave out films hardly anyone has heard of.
    pub known: bool,
}

/// What a filter looks at. Text is lower case.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    /// `|crime|drama|`
    pub genres: &'a str,
    pub language: &'a str,
    pub country: &'a str,
    pub network: &'a str,
    pub poster: bool,
    /// A film hardly anyone has heard of.
    pub obscure: bool,
}

/// Why a title was left out, for telling people what a filter hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    Genre,
    Language,
    Country,
    Network,
    Poster,
    Popularity,
}

impl Filter {
    /// What a new person starts with, until they say which languages they watch.
    pub fn starting() -> Self {
        let mut f = Self { poster: true, known: true, ..Self::default() };
        f.genre.add("-news,-talk-show,-reality,-soap,-game-show,-sport,-award-show");
        f
    }

    /// Takes the parts it knows from an address and leaves the rest for the page.
    pub fn parse<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut f = Self::default();
        for (name, value) in pairs {
            match name {
                "genre" => f.genre.add(value),
                "language" => f.language.add(value),
                "country" => f.country.add(value),
                "network" => f.network.add(value),
                "poster" => f.poster = value == "yes",
                "known" => f.known = value == "yes",
                _ => {}
            }
        }
        f
    }

    /// The same filter as name and value pairs, always in the same order.
    pub fn pairs(&self) -> Vec<(&'static str, String)> {
        let rules = [("genre", &self.genre), ("language", &self.language), ("country", &self.country), ("network", &self.network)];
        let mut out: Vec<_> = rules.into_iter().filter(|(_, r)| !r.is_empty()).map(|(n, r)| (n, r.write())).collect();
        if self.poster {
            out.push(("poster", "yes".into()));
        }
        if self.known {
            out.push(("known", "yes".into()));
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `None` when the title is shown.
    pub fn hides(&self, f: &Facts) -> Option<Why> {
        let one = std::iter::once::<&str>;
        if !self.genre.allows(f.genres.split('|')) {
            Some(Why::Genre)
        } else if !self.language.allows(one(f.language)) {
            Some(Why::Language)
        } else if !self.country.allows(one(f.country)) {
            Some(Why::Country)
        } else if !self.network.allows(one(f.network)) {
            Some(Why::Network)
        } else if self.poster && !f.poster {
            Some(Why::Poster)
        } else if self.known && f.obscure {
            Some(Why::Popularity)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRAMA: Facts = Facts { genres: "|crime|drama|", language: "en", country: "us", network: "hbo", poster: true, obscure: false };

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
