//! What is known about titles, and whose word is taken when services differ.

use jiff::tz::TimeZone;

/// Services in order of how much they know about when something airs. A higher one's word replaces
/// a lower one's, and never the other way round.
pub mod source {
    pub const TMDB: i64 = 1;
    pub const SIMKL: i64 = 2;
    pub const TRAKT: i64 = 3;
}

/// The time zone a country's television keeps, for telling which day a moment falls on there.
/// Large countries use the zone their main networks schedule by.
pub fn home_zone(country: &str) -> &'static str {
    match country {
        "gb" | "ie" | "pt" => "Europe/London",
        "jp" => "Asia/Tokyo",
        "kr" => "Asia/Seoul",
        "cn" | "tw" | "hk" | "sg" | "my" | "ph" => "Asia/Shanghai",
        "in" => "Asia/Kolkata",
        "th" | "vn" | "id" => "Asia/Bangkok",
        "au" => "Australia/Sydney",
        "nz" => "Pacific/Auckland",
        "br" | "ar" => "America/Sao_Paulo",
        "mx" => "America/Mexico_City",
        "tr" | "sa" | "ru" => "Europe/Istanbul",
        "gr" | "fi" | "ua" | "ro" | "il" | "eg" | "za" => "Europe/Athens",
        "fr" | "de" | "es" | "it" | "nl" | "be" | "se" | "no" | "dk" | "pl" | "cz" | "hu" | "at" | "ch" | "hr" | "sk" | "rs" => {
            "Europe/Paris"
        }
        _ => "America/New_York",
    }
}

/// Whether a moment is midnight where a title is from. Services write that when they know the day
/// and not the time, so taking it literally would show it at an hour it doesn't air, and on the
/// day before for anyone further west.
pub fn only_a_day(at: i64, zone: &TimeZone) -> bool {
    distrakkl_rules::day::begins(distrakkl_rules::day::of_moment(at, zone), zone) == at
}

/// One spelling for each stage of a title's life.
pub fn status(s: &str) -> &'static str {
    match s.to_lowercase().replace(['_', '-'], " ").as_str() {
        "returning series" | "airing" | "ongoing" => "returning",
        "ended" => "ended",
        "canceled" | "cancelled" => "cancelled",
        "released" => "released",
        "in production" | "post production" | "planned" | "tba" | "rumored" | "upcoming" | "soon" | "premiere" => "upcoming",
        "pilot" => "pilot",
        _ => "",
    }
}
