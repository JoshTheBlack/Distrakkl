//! Calendars, marks, titles, subscriptions and shared pages.

use super::{Address, Answer, Asked, Body, DONE, Done, Made, Said, day_of, month_of};
use crate::{
    App,
    auth::KeyUser,
    calendar::{Ask, Card, Found, Kind, Mark, Tally, View, parse_query},
    distrakt::{Details, Viewing, When},
    error::{ApiFail, Fail},
    feeds::Feed,
    libraries::{Kind as Library, Sent, Standing},
    lookup::{Extras, Quick},
    shares::{Feature, Page, Share},
    titles::Title,
};
use axum::{
    Json,
    extract::{Path, RawQuery, State},
};
use distrakkl_rules::day;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn routes() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::new()
        .routes(routes!(calendar))
        .routes(routes!(networks))
        .routes(routes!(counts))
        .routes(routes!(news, seen_news))
        .routes(routes!(views, save_view))
        .routes(routes!(remove_view))
        .routes(routes!(feeds, make_feed))
        .routes(routes!(remove_feed))
        .routes(routes!(shares, make_share))
        .routes(routes!(change_share, remove_share))
        .routes(routes!(move_share))
        .routes(routes!(could_feature, feature))
        .routes(routes!(share_in_posts, share_not_in_posts))
        .routes(routes!(search))
        .routes(routes!(details))
        .routes(routes!(extras))
        .routes(routes!(fetch_season))
        .routes(routes!(mark))
        .routes(routes!(saw, unsaw))
        .routes(routes!(viewings))
        .routes(routes!(quick))
        .routes(routes!(standings))
        .routes(routes!(send_to))
        .routes(routes!(send_all))
}

/// Values can be several with commas between them. One with a minus in front is left out instead.
#[derive(Deserialize, IntoParams)]
#[allow(dead_code)] // Describes the parameters; `parse_query` reads them.
struct CalendarQuery {
    /// series, premieres, finales, all, movies or watching.
    kind: String,
    /// The first day. Today when left out.
    from: Option<String>,
    /// The last day, at most 92 after the first. A week when left out.
    to: Option<String>,
    /// Such as `drama,-news`.
    genre: Option<String>,
    /// Such as `en,ja`.
    language: Option<String>,
    /// Such as `us,gb`.
    country: Option<String>,
    network: Option<String>,
    /// Such as `returning,-ended`.
    status: Option<String>,
    /// American age ratings, such as `-tv-y,-g`. Unrated titles are `unknown`.
    age: Option<String>,
    /// What kind of show: scripted, miniseries, documentary, reality, talk-show, news or video.
    form: Option<String>,
    /// TMDB's keywords.
    keyword: Option<String>,
    /// Which of tmdb, simkl and trakt list it.
    service: Option<String>,
    /// For films: the countries whose release dates count, such as `us,gb`.
    market: Option<String>,
    /// For films: limited, cinema, digital, disc or tv.
    release: Option<String>,
    /// `yes` leaves out titles missing two of country, language and poster.
    whole: Option<String>,
    /// `yes` leaves out titles only one service lists.
    shared: Option<String>,
    /// `yes` leaves out shows that only TMDB lists and that have no network.
    placed: Option<String>,
    /// `yes` gives only what you're watching.
    mine: Option<String>,
    /// A moment. What was first listed after it is marked as new.
    since: Option<i64>,
    /// `yes` leaves out titles without a poster.
    poster: Option<String>,
    /// `yes` leaves out films hardly anyone has heard of.
    known: Option<String>,
    /// `yes` uses your usual filter instead of the values above.
    usual: Option<String>,
    /// `yes` also gives what you hid.
    hidden: Option<String>,
    /// `yes` also gives what the filter leaves out, saying why.
    left_out: Option<String>,
}

/// What is on.
#[utoipa::path(get, path = "/api/v1/calendar", tag = "Calendar", params(CalendarQuery), responses((status = 200, body = Found)))]
async fn calendar(State(app): State<Arc<App>>, KeyUser(u): KeyUser, RawQuery(raw): RawQuery) -> Answer<Found> {
    let raw = raw.unwrap_or_default();
    let (kind, mut filter) = parse_query(&raw)?;
    let get = |name: &str| url::form_urlencoded::parse(raw.as_bytes()).find(|p| p.0 == name).map(|p| p.1.into_owned());
    let yes = |name: &str| get(name).is_some_and(|v| v == "yes");
    if yes("usual") {
        filter = u.prefs.usual(kind == Kind::Movies);
    }
    let from = get("from").map_or(Ok(u.today()), |d| day_of(&d))?;
    let to = get("to").map_or(Ok(from + 6), |d| day_of(&d))?;
    if to < from || to - from > 92 {
        return Err(ApiFail(Fail::bad("Ask for up to 93 days at once, the first one first.")));
    }
    let since = get("since").and_then(|s| s.parse().ok());
    let mut found = app
        .calendar(
            &u,
            &Ask { hidden: yes("hidden"), left_out: yes("left_out"), mine: yes("mine"), since, ..Ask::new(kind, from, to, filter) },
        )
        .await?;
    app.dress(&u, &mut found.cards).await?;
    Ok(Json(found))
}

/// How many titles a month of one of your calendars had, on the days you looked at it.
#[utoipa::path(get, path = "/api/v1/calendar/{kind}/{month}/counts", tag = "Calendar", params(("kind" = Kind, Path), ("month" = String, Path)), responses((status = 200, body = Vec<Tally>)))]
async fn counts(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path((kind, month)): Path<(Kind, String)>) -> Answer<Vec<Tally>> {
    Ok(Json(app.tallies(&u, kind, month_of(&month)?).await?))
}

/// What is new on a month of a calendar since you last said that you've seen it, with your usual
/// filter. The first time, it is what came after your last visit to that page.
#[utoipa::path(get, path = "/api/v1/calendar/{kind}/{month}/new", tag = "Calendar", params(("kind" = Kind, Path), ("month" = String, Path)), responses((status = 200, body = Vec<Card>)))]
async fn news(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path((kind, month)): Path<(Kind, String)>) -> Answer<Vec<Card>> {
    let month = month_of(&month)?;
    let (from, to) = Ask::month(month);
    let ask = Ask::new(kind, from, to, u.prefs.usual(kind == Kind::Movies));
    let mut cards = app.month_with_news(&u, month, &ask).await?.cards;
    cards.retain(|c| c.new);
    app.dress(&u, &mut cards).await?;
    Ok(Json(cards))
}

/// Say that you've seen all that is new on a month, whatever your filter.
#[utoipa::path(delete, path = "/api/v1/calendar/{kind}/{month}/new", tag = "Calendar", params(("kind" = Kind, Path), ("month" = String, Path)), responses((status = 204)))]
async fn seen_news(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path((kind, month)): Path<(Kind, String)>) -> Done {
    app.seen_news(&u, kind, month_of(&month)?, None).await?;
    DONE
}

/// The networks with the most on these weeks, for filtering by.
#[utoipa::path(get, path = "/api/v1/networks", tag = "Calendar", responses((status = 200, body = Vec<String>)))]
async fn networks(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<String>> {
    Ok(Json(app.networks(u.today()).await?.to_vec()))
}

/// Your saved views.
#[utoipa::path(get, path = "/api/v1/views", tag = "Calendar", responses((status = 200, body = Vec<View>)))]
async fn views(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<View>> {
    Ok(Json(app.views(&u).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewView {
    name: String,
    /// What it shows, such as `kind=premieres&genre=-news`.
    query: String,
}

/// Save a view of the calendar.
#[utoipa::path(post, path = "/api/v1/views", tag = "Calendar", request_body = NewView, responses((status = 200, body = Made)))]
async fn save_view(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(v): Body<NewView>) -> Answer<Made> {
    Ok(Json(Made { id: app.save_view(&u, &v.name, &v.query).await? }))
}

/// Remove a saved view.
#[utoipa::path(delete, path = "/api/v1/views/{id}", tag = "Calendar", responses((status = 204)))]
async fn remove_view(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.remove_view(&u, id).await?;
    DONE
}

/// The calendars other programs subscribe to.
#[utoipa::path(get, path = "/api/v1/feeds", tag = "Calendar", responses((status = 200, body = Vec<Feed>)))]
async fn feeds(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Feed>> {
    Ok(Json(app.feeds(&u).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewFeed {
    name: String,
    /// What it shows, such as `kind=watching`.
    query: String,
    /// Entries without a time, at the top of the day.
    #[serde(default)]
    all_day: bool,
}

/// Make a calendar for other programs. Its address is only given this once.
#[utoipa::path(post, path = "/api/v1/feeds", tag = "Calendar", request_body = NewFeed, responses((status = 200, body = Address)))]
async fn make_feed(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(f): Body<NewFeed>) -> Answer<Address> {
    Ok(Json(Address { address: app.make_feed(&u, &f.name, &f.query, f.all_day).await? }))
}

/// Remove such a calendar. Its address stops working.
#[utoipa::path(delete, path = "/api/v1/feeds/{id}", tag = "Calendar", responses((status = 204)))]
async fn remove_feed(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.remove_feed(&u, id).await?;
    DONE
}

/// Your shared pages.
#[utoipa::path(get, path = "/api/v1/shares", tag = "Calendar", responses((status = 200, body = Vec<Share>)))]
async fn shares(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Share>> {
    Ok(Json(app.shares(&u).await?))
}

#[derive(Deserialize, ToSchema)]
struct NewShare {
    /// The end of its address. Without one it gets an address nobody can guess.
    #[serde(default)]
    ending: String,
    #[serde(default)]
    page: Page,
}

/// Share what you're watching with anyone who has the page's address.
#[utoipa::path(post, path = "/api/v1/shares", tag = "Calendar", request_body = NewShare, responses((status = 200, body = Address)))]
async fn make_share(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(s): Body<NewShare>) -> Answer<Address> {
    Ok(Json(Address { address: app.make_share(&u, &s.page, &s.ending).await? }))
}

/// Change what a page shows. What you leave out goes back to how a new page starts.
#[utoipa::path(put, path = "/api/v1/shares/{id}", tag = "Calendar", request_body = Page, responses((status = 204)))]
async fn change_share(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(p): Body<Page>) -> Done {
    app.change_share(&u, id, &p).await?;
    DONE
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Ending {
    /// Without one it gets an address nobody can guess.
    #[serde(default)]
    ending: String,
}

/// Give a page another address. The old one stops working, and nobody else can take it.
#[utoipa::path(put, path = "/api/v1/shares/{id}/address", tag = "Calendar", request_body = Ending, responses((status = 200, body = Address)))]
async fn move_share(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(e): Body<Ending>) -> Answer<Address> {
    Ok(Json(Address { address: app.move_share(&u, id, &e.ending).await? }))
}

/// Stop sharing a page.
#[utoipa::path(delete, path = "/api/v1/shares/{id}", tag = "Calendar", responses((status = 204)))]
async fn remove_share(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.remove_share(&u, id).await?;
    DONE
}

/// What could be in the preview picture other sites show of a page, that month.
#[utoipa::path(get, path = "/api/v1/shares/{id}/picture/{month}", tag = "Calendar", responses((status = 200, body = Vec<Feature>)))]
async fn could_feature(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path((id, month)): Path<(i64, String)>) -> Answer<Vec<Feature>> {
    Ok(Json(app.could_feature(&u, id, Some(month_of(&month)?)).await?.titles))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Featured {
    /// Up to ten. The best known titles fill the places that are left.
    titles: Vec<i64>,
}

/// Choose which titles are certain to be in that picture. Replaces what was chosen before.
#[utoipa::path(put, path = "/api/v1/shares/{id}/picture/{month}", tag = "Calendar", request_body = Featured, responses((status = 204)))]
async fn feature(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, month)): Path<(i64, String)>,
    Body(f): Body<Featured>,
) -> Done {
    app.feature(&u, id, month_of(&month)?, &f.titles).await?;
    DONE
}

/// Write this page's address under your posts.
#[utoipa::path(put, path = "/api/v1/shares/{id}/in-posts", tag = "Calendar", responses((status = 204)))]
async fn share_in_posts(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.share_in_posts(&u, id).await?;
    DONE
}

/// Write no address under your posts.
#[utoipa::path(delete, path = "/api/v1/shares/{id}/in-posts", tag = "Calendar", responses((status = 204)))]
async fn share_not_in_posts(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(_id): Path<i64>) -> Done {
    app.share_in_posts(&u, 0).await?;
    DONE
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct Words {
    q: String,
}

#[derive(Serialize, ToSchema)]
struct Results {
    titles: Vec<Title>,
    /// Why the answer is incomplete, if it is.
    note: Option<String>,
}

/// Find shows and films by name.
#[utoipa::path(get, path = "/api/v1/titles", tag = "Titles", params(Words), responses((status = 200, body = Results)))]
async fn search(State(app): State<Arc<App>>, KeyUser(_u): KeyUser, Asked(w): Asked<Words>) -> Answer<Results> {
    let (titles, note) = app.search(&w.q).await?;
    Ok(Json(Results { titles, note }))
}

/// Titles already here with these words in their name, at most 8, for suggestions while typing.
#[utoipa::path(get, path = "/api/v1/search/quick", tag = "Titles", params(Words), responses((status = 200, body = Vec<Quick>)))]
async fn quick(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Asked(w): Asked<Words>) -> Answer<Vec<Quick>> {
    Ok(Json(app.quick(&u, &w.q).await?))
}

/// Everything about a title, with what you've seen of it.
#[utoipa::path(get, path = "/api/v1/titles/{id}", tag = "Titles", responses((status = 200, body = Details)))]
async fn details(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Details> {
    app.freshen(id).await;
    Ok(Json(app.details(&u, id).await?))
}

/// Its cast and videos. Nothing when TMDB doesn't have it.
#[utoipa::path(get, path = "/api/v1/titles/{id}/extras", tag = "Titles", responses((status = 200, body = Option<Extras>)))]
async fn extras(State(app): State<Arc<App>>, KeyUser(_u): KeyUser, Path(id): Path<i64>) -> Answer<Option<Extras>> {
    Ok(Json(app.extras(id).await?))
}

/// Look for all episodes of a season, when some are missing.
#[utoipa::path(post, path = "/api/v1/titles/{id}/seasons/{number}/fetch", tag = "Titles", responses((status = 200, body = Details)))]
async fn fetch_season(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path((id, number)): Path<(i64, i64)>) -> Answer<Details> {
    app.fetch_seasons(id, &[number]).await?;
    Ok(Json(app.details(&u, id).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewMark {
    mark: Mark,
    /// The season you're watching. The likeliest one when left out.
    season: Option<i64>,
}

/// Mark a title. Watching puts it on your Distrakt list, and hidden takes it off your calendar.
#[utoipa::path(put, path = "/api/v1/titles/{id}/mark", tag = "Titles", request_body = NewMark, responses((status = 204)))]
async fn mark(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(m): Body<NewMark>) -> Done {
    match m.mark {
        Mark::Watching => app.watch(&u, id, m.season, true).await?,
        Mark::Hidden => app.hide(&u, id, true).await?,
        Mark::None => {
            app.watch(&u, id, None, false).await?;
            app.hide(&u, id, false).await?;
        }
    }
    DONE
}

/// One episode, or a film when both are left out.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Seen {
    #[serde(default)]
    season: i64,
    #[serde(default)]
    episode: i64,
    /// Also every earlier episode of the season.
    #[serde(default)]
    up_to: bool,
    /// The day you saw it. Now when both this and `at` are left out.
    on: Option<String>,
    /// The moment you saw it, in seconds since 1970, or 0 when nobody remembers.
    at: Option<i64>,
    /// Instead of `on` and `at`.
    #[serde(default)]
    when: When,
}

/// Mark something as seen here. Linked accounts aren't told.
#[utoipa::path(post, path = "/api/v1/titles/{id}/seen", tag = "Titles", request_body = Seen, responses((status = 204)))]
async fn saw(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(s): Body<Seen>) -> Done {
    // Noon, for a day without a time.
    let on = s.on.as_deref().map(day_of).transpose()?.map(|d| day::begins(d, &u.zone) + 43_200);
    let at = match s.at.or(on) {
        Some(at) => at,
        None => app.moment(&u, id, s.season, s.episode, s.when).await?,
    };
    app.saw(&u, id, s.season, s.episode, s.up_to, Some(at)).await?;
    DONE
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct Which {
    #[serde(default)]
    season: i64,
    /// All marks of the season when left out.
    episode: Option<i64>,
    /// Only the mark for this moment.
    at: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct What {
    #[serde(default)]
    season: i64,
    #[serde(default)]
    episode: i64,
}

/// Every time you saw an episode or film, latest first.
#[utoipa::path(get, path = "/api/v1/titles/{id}/viewings", tag = "Titles", params(("id" = i64, Path), What), responses((status = 200, body = Vec<Viewing>)))]
async fn viewings(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Asked(w): Asked<What>) -> Answer<Vec<Viewing>> {
    Ok(Json(app.viewings(&u, id, w.season, w.episode).await?))
}

/// Take back marks made here.
#[utoipa::path(delete, path = "/api/v1/titles/{id}/seen", tag = "Titles", params(Which), responses((status = 204)))]
async fn unsaw(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Asked(w): Asked<Which>) -> Done {
    app.unsaw(&u, id, w.season, w.episode, w.at).await?;
    DONE
}

/// Which of your servers could take a title, and whether they have it.
#[utoipa::path(get, path = "/api/v1/titles/{id}/servers", tag = "Titles", responses((status = 200, body = Vec<Standing>)))]
async fn standings(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Vec<Standing>> {
    Ok(Json(app.standings(&u, id).await?))
}

/// Send a title to Sonarr, Radarr or Seerr.
#[utoipa::path(post, path = "/api/v1/titles/{id}/servers/{kind}", tag = "Titles", params(("id" = i64, Path), ("kind" = Library, Path)), responses((status = 200, body = Said)))]
async fn send_to(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path((id, kind)): Path<(i64, Library)>) -> Answer<Said> {
    Ok(Json(Said { said: app.send_to(&u, kind, id).await? }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Several {
    /// At most 300.
    titles: Vec<i64>,
}

/// Send several titles to Sonarr, Radarr or Seerr. What it has already is left alone.
#[utoipa::path(post, path = "/api/v1/servers/{kind}/titles", tag = "Titles", params(("kind" = Library, Path)), request_body = Several, responses((status = 200, body = Vec<Sent>)))]
async fn send_all(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path(kind): Path<Library>,
    Body(s): Body<Several>,
) -> Answer<Vec<Sent>> {
    Ok(Json(app.send_all(&u, kind, &s.titles).await?))
}
