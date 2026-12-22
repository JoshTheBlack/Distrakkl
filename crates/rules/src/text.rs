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
    fn genres_from_different_services_agree() {
        assert_eq!(genre_list(["Sci-Fi & Fantasy", "science-fiction", "Drama"]), "|drama|fantasy|science-fiction|");
        assert_eq!(genre_list(["Talk", "talk-show", "Talk Show"]), "|talk-show|");
        assert_eq!(genre_list([]), "");
    }
}
