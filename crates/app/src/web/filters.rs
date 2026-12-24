//! The panel beside the calendar that says what it leaves out.
//!
//! Every press is kept at once, and can be taken back. On a page with a filter of its own, such as
//! a saved view, it changes only that page's address.

use super::{
    calendar::{Q, Side},
    shell::{self, csrf},
};
use crate::{
    auth::User,
    calendar::{Found, Kind},
    error::{Fail, Res},
    names,
};
use distrakkl_rules::{
    filter::{Filter, Rule, UNKNOWN},
    text::number,
};
use maud::{Html, html};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub type Words = Vec<(String, String)>;

/// Where the presses in a list go, and what changes on the page besides its main part.
pub struct Sends<'a> {
    pub to: &'a str,
    pub live: &'a str,
}

const HERE: Sends = Sends { to: "/calendar/filter", live: LIVE };

/// The parts of the panel that change with every press. The lists stay, with whatever was typed
/// or scrolled in them.
const LIVE: &str = "#top,#filters-on,#filters-now,#filters-end,#sum-genre,#sum-country,#sum-language,#sum-network,#sum-age,#sum-form,#sum-status,#sum-keyword,#sum-service,#sum-market,#sum-release,#sum-more";

/// Everything, for what changes the lists themselves.
const ALL: &str = "#top,#side";

/// Lists that aren't complete, where something can be added by typing it.
const OPEN: [&str; 7] = ["genre", "country", "language", "network", "age", "keyword", "market"];

/// What a link needs to change the calendar and its panel without leaving the page.
pub fn stay(to: &str, label: Html, class: &str) -> Html {
    html! { a class=(class) href=(to) hx-get=(to) hx-target="main" hx-select="main" hx-select-oob="#top,#side" hx-swap="outerHTML show:none" hx-replace-url="true" { (label) } }
}

/// What a form says a filter is. Its lists are called `of:genre` and so on, because a field called
/// just `form` would hide what scripts know a form by. `add` and `drop` are buttons that change one list.
pub fn asked(fields: &[(String, String)]) -> Res<Filter> {
    let get = |n: &str| fields.iter().find(|f| f.0 == n).map_or("", |f| f.1.as_str());
    let mut f = Filter::parse(fields.iter().map(|(n, v)| (n.strip_prefix("of:").unwrap_or(n), v.as_str())));
    if let Some(r) = f.rule_mut(get("drop")) {
        *r = Rule::default();
    }
    if let Some((name, way)) = get("add").split_once(':') {
        let r = f.rule_mut(name).filter(|_| OPEN.contains(&name)).ok_or_else(|| Fail::missing("such filter"))?;
        for said in get(&format!("new:{name}")).split(',').filter(|s| !s.trim().is_empty()).take(50) {
            let Some(v) = names::meant(name, said) else {
                return Err(Fail::bad(format!("“{}” isn't known here. Try its two-letter code.", said.trim())));
            };
            let (to, from) = if way == "-" { (&mut r.never, &mut r.only) } else { (&mut r.only, &mut r.never) };
            from.remove(&v);
            to.insert(v);
        }
    }
    Ok(f)
}

/// How many titles have each value, by the name of the fact.
fn counts(all: &Found) -> HashMap<&'static str, HashMap<String, usize>> {
    let mut out: HashMap<&'static str, HashMap<String, usize>> = HashMap::new();
    let mut once = BTreeSet::new();
    for c in all.cards.iter().filter(|c| once.insert(c.title)) {
        let one = [
            ("country", &c.country),
            ("language", &c.language),
            ("network", &c.network),
            ("age", &c.age),
            ("form", &c.form),
            ("status", &c.status),
        ];
        let genres: Vec<_> =
            if c.genres.is_empty() { vec![("genre", UNKNOWN)] } else { c.genres.iter().map(|g| ("genre", g.as_str())).collect() };
        let services = distrakkl_rules::filter::service_names(c.services).map(|s| ("service", s));
        let one = one.into_iter().map(|(n, v)| (n, if v.is_empty() { UNKNOWN } else { v.as_str() }));
        for (n, v) in one.chain(genres).chain(services) {
            *out.entry(n).or_default().entry(v.to_lowercase()).or_default() += 1;
        }
    }
    out
}

fn few(list: &BTreeSet<String>, say: &impl Fn(&str) -> String) -> String {
    let some = list.iter().take(3).map(|v| say(v)).collect::<Vec<_>>().join(", ");
    if list.len() > 3 { format!("{some} and {} more", list.len() - 3) } else { some }
}

/// One kind of fact: what is chosen, and every value with a plus and a minus.
pub fn fact(s: &Sends, title: &str, name: &str, r: &Rule, list: &Words, counts: Option<&HashMap<String, usize>>, cut: usize) -> Html {
    let known: HashMap<&str, &str> = list.iter().map(|(v, l)| (v.as_str(), l.as_str())).collect();
    let say = |v: &str| known.get(v).map_or_else(|| names::fact(name, v), |l| l.to_string());
    let n = |v: &str| counts.and_then(|c| c.get(v)).copied().unwrap_or(0);
    // What is chosen comes first, then what there is most of.
    let mut rows: Vec<String> = r.only.iter().chain(&r.never).cloned().collect();
    let mut have: BTreeSet<String> = rows.iter().cloned().collect();
    let mut rest: Vec<String> = list
        .iter()
        .map(|l| l.0.clone())
        .chain(counts.into_iter().flat_map(|c| c.keys().cloned()))
        .filter(|v| have.insert(v.clone()))
        .collect();
    rest.sort_by_cached_key(|v| (std::cmp::Reverse(n(v)), list.iter().position(|l| l.0 == *v), v.clone()));
    rows.extend(rest);
    let open = OPEN.contains(&name);
    let find = if open { "Find or add" } else { "Find" };
    html! {
        details.fact name="fact" {
            summary {
                span.grow id={ "sum-" (name) } {
                    b { (title) } @if cut > 0 { span.cut { "hides " (number(cut)) } }
                    span.says {
                        @if r.is_empty() { span.faint { "Everything" } }
                        @if !r.only.is_empty() { span.only { "Only " (few(&r.only, &say)) } }
                        @if !r.never.is_empty() { span.never { "Not " (few(&r.never, &say)) } }
                    }
                }
            }
            div.values id={ "list-" (name) } {
                @if open || rows.len() > 12 { input type="search" name={ "new:" (name) } data-narrow placeholder=(find) aria-label={ (find) ": " (title) } maxlength="500" autocomplete="off"; }
                @if open {
                    @let oob = format!("{},#list-{name}", s.live);
                    div.new hidden {
                        span.grow { "Add " b data-said { "it" } }
                        button.p type="submit" name="add" value={ (name) ":+" } hx-post=(s.to) hx-select-oob=(oob) title="Show only this" { "+" }
                        button.m type="submit" name="add" value={ (name) ":-" } hx-post=(s.to) hx-select-oob=(oob) title="Leave this out" { "−" }
                    }
                }
                ul {
                    @for v in &rows {
                        @let l = say(v);
                        li {
                            span.grow { (l) } @if counts.is_some() { i { (number(n(v))) } }
                            label.p title="Show only this" { input type="checkbox" name={ "of:" (name) } value=(v) aria-label={ "Only " (l) } checked[r.only.contains(v)]; "+" }
                            label.m title="Leave this out" { input type="checkbox" name={ "of:" (name) } value={ "-" (v) } aria-label={ "Not " (l) } checked[r.never.contains(v)]; "−" }
                        }
                    }
                }
                @if rows.is_empty() { p.faint { "Type a word to add it." } }
                @if !r.is_empty() { button.small.plain type="submit" name="drop" value=(name) hx-post=(s.to) hx-select-oob={ (s.live) ",#list-" (name) } { "Clear this list" } }
            }
        }
    }
}

/// The panel. `all` is the same calendar with nothing left out, to count what there is.
pub fn panel(u: &User, q: &Q, found: &Found, all: &Found, networks: &[String]) -> Html {
    let films = q.films();
    let kept = u.prefs.kept(films);
    let f = if q.own { &q.filter } else { &kept };
    let paused = u.prefs.paused && !q.own;
    let counts = counts(all);
    let cut = |w: &str| found.left_out.get(w).copied().unwrap_or(0);
    let words = |l: &[(&str, &str)]| -> Words { l.iter().map(|(v, w)| (v.to_string(), w.to_string())).collect() };
    let countries = &names::COUNTRIES[..names::COUNTRIES.len() - 1];
    let ages: Vec<_> = names::AGES.iter().filter(|a| a.0 == UNKNOWN || a.0.starts_with("tv-") != films).copied().collect();
    // Networks are kept in lower case, and named as the services write them.
    let networks: BTreeMap<String, String> =
        all.cards.iter().map(|c| &c.network).filter(|n| !n.is_empty()).chain(networks).map(|n| (n.to_lowercase(), n.clone())).collect();
    let mut networks: Words = networks.into_iter().collect();
    networks.push((UNKNOWN.into(), "Not known".into()));
    let one = |title: &str, name: &'static str, r: &Rule, list: Words| fact(&HERE, title, name, r, &list, counts.get(name), cut(name));
    let plain = |title: &str, name: &'static str, r: &Rule, list: Words| fact(&HERE, title, name, r, &list, None, cut(name));
    let more: Vec<(&str, bool, &str, usize)> = [
        ("poster", f.poster, "Titles without a poster", cut("poster")),
        ("known", f.known, "Films hardly anyone has heard of", cut("popularity")),
        ("whole", f.whole, "Titles missing two of: country, language, poster", cut("incomplete")),
        ("shared", f.shared, "Titles only one service lists", cut("single")),
        ("placed", f.placed, "Shows only TMDB lists, without a network", cut("unplaced")),
    ]
    .into_iter()
    .filter(|m| m.0 != if films { "placed" } else { "known" })
    .collect();
    let shown: BTreeSet<i64> = found.cards.iter().filter(|c| c.left_out.is_none()).map(|c| c.title).collect();
    let left: usize = found.left_out.values().sum();
    let with = |filter: Filter, own: bool, left_out: bool| Q { filter, own, left_out, find: None, ..*q }.here();
    html! {
        header { h2 { "Filters" } span.grow {} (stay(&q.beside(Side::Nothing), html! { "✕" span.sr { "Close" } }, "btn small plain")) }
        form.switch id="filters-on" method="post" action="/calendar/look" {
            (csrf(u))
            button name="paused" value=(if u.prefs.paused { "no" } else { "yes" }) role="switch" aria-checked=(if u.prefs.paused { "false" } else { "true" }) {
                span.grow { @if u.prefs.paused { "Your filters are off" } @else { "Your filters are on" } }
                i {}
            }
        }
        nav.tabs aria-label="Which filter" {
            a href=(q.to(if films { Kind::Premieres } else { q.kind }, None, q.on)) aria-current=[(!films).then_some("page")] { "📺 TV" }
            a href=(q.to(Kind::Movies, None, q.on)) aria-current=[films.then_some("page")] { "🎬 Films" }
        }
        form id="filters-form" method="post" action="/calendar/filter" hx-post="/calendar/filter" hx-trigger="change" hx-target="main" hx-select="main" hx-select-oob=(LIVE) hx-swap="outerHTML show:none" hx-replace-url="true" hx-sync="this:queue last" {
            (csrf(u))
            input type="hidden" name="kind" value=(q.kind.slug());
            input type="hidden" name="back" value=(q.here().replacen("/calendar?", "", 1));
            // Without a script nothing happens until this is pressed. It also has to be the first
            // button, since that's the one Enter presses.
            button.noscript { "Show the result" }
            p.now id="filters-now" role="status" {
                b { (number(shown.len())) } " shown"
                @if left > 0 { ", " b { (number(left)) } " left out. " (stay(&with(q.filter.clone(), q.own, !q.left_out), html! { @if q.left_out { "Don't show them" } @else { "Show them too" } }, "")) }
                @if q.kind == Kind::Watching { ". Filters don't touch what you're watching." }
                @if paused { ". Nothing is filtered until you switch them on." }
            }
            p.faint.key { b.p { "+" } " only these " b.m { "−" } " leave out" }
            (one("Countries", "country", &f.country, words(names::COUNTRIES)))
            (one("Languages", "language", &f.language, words(names::LANGUAGES)))
            (one("Genres", "genre", &f.genre, names::GENRES.iter().map(|g| (g.to_string(), names::genre(g))).collect()))
            (one("Networks", "network", &f.network, networks))
            @if !films { (one("Kind of show", "form", &f.form, words(names::FORMS))) }
            (one("Age rating", "age", &f.age, words(&ages)))
            (one("Status", "status", &f.status, words(names::STATUSES)))
            @if films {
                (plain("Released where", "market", &f.market, words(countries)))
                (plain("Released how", "release", &f.release, words(names::RELEASES)))
            }
            (plain("Keywords", "keyword", &f.keyword, vec![]))
            (one("Services", "service", &f.service, words(names::SERVICES)))
            details.fact name="fact" {
                summary { span.grow id="sum-more" {
                    b { "Also leave out" } @let n: usize = more.iter().map(|m| m.3).sum(); @if n > 0 { span.cut { "hides " (number(n)) } }
                    span.says { @let on: Vec<_> = more.iter().filter(|m| m.1).map(|m| m.2).collect(); @if on.is_empty() { span.faint { "Nothing" } } @else { span.never { (on.join(". ")) } } }
                } }
                div.values { @for (name, on, says, _) in &more { (shell::check(name, "yes", *on, html! { (says) })) } }
            }
            p.faint { "Titles you are watching, or have watched before, are always shown." }
            footer id="filters-end" {
                @if q.own {
                    span.grow { "This page has a filter of its own." }
                    (stay(&q.usual(), html! { "Use mine" }, "btn small"))
                    button.small type="submit" name="keep" value="yes" hx-post="/calendar/filter" hx-select-oob=(ALL) { "Keep as mine" }
                } @else {
                    span.grow.faint { "Saved as you go." }
                    @if u.prefs.can_go_back(films) { button.small type="submit" name="undo" value="yes" hx-post="/calendar/filter" hx-select-oob=(ALL) { "Undo" } }
                    @if !f.is_empty() { button.small.plain type="submit" name="clear" value="yes" hx-post="/calendar/filter" hx-select-oob=(ALL) { "Clear all" } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(list: &[(&str, &str)]) -> Res<Filter> {
        asked(&list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>())
    }

    #[test]
    fn a_list_can_let_in_and_keep_out() {
        let f = of(&[("of:genre", "drama"), ("of:genre", "-anime"), ("of:language", "en"), ("poster", "yes"), ("new:genre", "half typed")])
            .unwrap();
        assert_eq!(f.pairs(), [("genre", "drama,-anime".to_string()), ("language", "en".into()), ("poster", "yes".into())]);
    }

    #[test]
    fn typed_values_join_the_list_they_belong_to() {
        let f = of(&[("country", "-de"), ("add", "country:+"), ("new:country", "Germany, jp")]).unwrap();
        assert_eq!(f.pairs(), [("country", "de,jp".to_string())]);
        assert!(of(&[("add", "country:-"), ("new:country", "Atlantis")]).is_err());
        assert!(of(&[("add", "release:+"), ("new:release", "cinema")]).is_err());
        assert!(of(&[("genre", "drama"), ("drop", "genre")]).unwrap().is_empty());
    }
}
