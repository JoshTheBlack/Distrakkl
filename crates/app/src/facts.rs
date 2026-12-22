//! What is known about titles, and whose word is taken when services differ.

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
