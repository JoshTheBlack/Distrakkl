//! Titles and genres in one consistent form.

/// How a title is sorted and searched: lower case, no accents, no leading article.
pub fn sort_key(title: &str) -> String {
    let t: String = title.trim().chars().flat_map(char::to_lowercase).map(plain).collect();
    let t = ["the ", "a ", "an "].iter().find_map(|a| t.strip_prefix(a)).unwrap_or(&t);
    // The database indexes at most 191 characters.
    t.trim().chars().take(191).collect()
}

/// The unaccented form of the accented letters used in Western European titles.
fn plain(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        '’' | '‘' => '\'',
        c => c,
    }
}

/// One service says "Sci-Fi & Fantasy" and another "science-fiction". Returns our names for it.
pub fn genres(name: &str) -> Vec<String> {
    let slug: String =
        name.trim().to_lowercase().replace('&', " ").split([' ', '-', '_']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    let known: &[&str] = match slug.as_str() {
        "action-adventure" => &["action", "adventure"],
        "sci-fi-fantasy" => &["science-fiction", "fantasy"],
        "war-politics" => &["war", "politics"],
        "sci-fi" => &["science-fiction"],
        "talk" => &["talk-show"],
        "game" => &["game-show"],
        "kids" => &["children"],
        "sports" | "sporting-event" => &["sport"],
        "music" | "musical" => &["music"],
        "awards-show" | "award" => &["award-show"],
        "" => &[],
        _ => return vec![slug],
    };
    known.iter().map(|s| s.to_string()).collect()
}

/// `|crime|drama|`, so that one genre can be looked for exactly.
pub fn genre_list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut all: Vec<String> = names.into_iter().flat_map(genres).collect();
    all.sort();
    all.dedup();
    if all.is_empty() { String::new() } else { format!("|{}|", all.join("|")) }
}

/// A number as people read it, such as 12,345.
pub fn number(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A length of time in its largest unit, such as "3 hours".
pub fn span(seconds: i64) -> String {
    let (n, unit) = match seconds {
        ..90 => (seconds.max(1), "second"),
        90..5_400 => (seconds / 60, "minute"),
        5_400..129_600 => (seconds / 3_600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_sort_the_way_people_expect() {
        assert_eq!(sort_key("The Westies"), "westies");
        assert_eq!(sort_key("A Good Girl's Guide to Murder"), "good girl's guide to murder");
        assert_eq!(sort_key("Élite"), "elite");
        assert_eq!(sort_key("Theodora"), "theodora");
        assert_eq!(sort_key("The"), "the");
    }

    #[test]
    fn numbers_and_times_read_well() {
        assert_eq!([0, 999, 1_000, 1_234_567].map(number), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!([0, 1, 89, 90, 7_200, 200_000].map(span), ["1 second", "1 second", "89 seconds", "1 minute", "2 hours", "2 days"]);
    }

    #[test]
    fn genres_from_different_services_agree() {
        assert_eq!(genre_list(["Sci-Fi & Fantasy", "science-fiction", "Drama"]), "|drama|fantasy|science-fiction|");
        assert_eq!(genre_list(["Talk", "talk-show", "Talk Show"]), "|talk-show|");
        assert_eq!(genre_list([]), "");
    }
}
