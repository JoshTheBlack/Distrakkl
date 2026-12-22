//! Calendars, marks, titles, subscriptions and shared pages.

use super::{Address, Answer, Asked, Body, DONE, Done, Made, Said, day_of, month_of};
use crate::{
    App,
    auth::KeyUser,
    calendar::{Ask, Found, Mark, View, parse_query},
    distrakt::Details,
    error::{ApiFail, Fail},
    feeds::Feed,
    libraries::{Kind as Library, Standing},
    lookup::Extras,
    shares::{Feature, Share},
    titles::Title,
};
use axum::{
    Json,
    extract::{Path, RawQuery, State},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn routes() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::new()
        .routes(routes!(calendar))
        .routes(routes!(networks))
        .routes(routes!(views, save_view))
        .routes(routes!(remove_view))
        .routes(routes!(feeds, make_feed))
        .routes(routes!(remove_feed))
        .routes(routes!(shares, make_share))
        .routes(routes!(remove_share))
        .routes(routes!(could_feature, feature))
        .routes(routes!(share_in_posts, share_not_in_posts))
        .routes(routes!(search))
        .routes(routes!(details))
        .routes(routes!(extras))
        .routes(routes!(fetch_season))
        .routes(routes!(mark))
        .routes(routes!(saw, unsaw))
        .routes(routes!(standings))
        .routes(routes!(send_to))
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
    /// `yes` leaves out titles without a poster.
    poster: Option<String>,
    /// `yes` leaves out films hardly anyone has heard of.
    known: Option<String>,
    /// `yes` uses your usual filter instead of the values above.
    usual: Option<String>,
    /// `yes` also gives what the filter leaves out or you hid, saying which it is.
    hidden: Option<String>,
}

/// What is on.
#[utoipa::path(get, path = "/api/v1/calendar", tag = "Calendar", params(CalendarQuery), responses((status = 200, body = Found)))]
async fn calendar(State(app): State<Arc<App>>, KeyUser(u): KeyUser, RawQuery(raw): RawQuery) -> Answer<Found> {
    let raw = raw.unwrap_or_default();
    let (kind, mut filter) = parse_query(&raw)?;
    let get = |name: &str| url::form_urlencoded::parse(raw.as_bytes()).find(|p| p.0 == name).map(|p| p.1.into_owned());
    let yes = |name: &str| get(name).is_some_and(|v| v == "yes");
    if yes("usual") {
        filter = u.prefs.filter();
    }
    let from = get("from").map_or(Ok(u.today()), |d| day_of(&d))?;
    let to = get("to").map_or(Ok(from + 6), |d| day_of(&d))?;
    if to < from || to - from > 92 {
        return Err(ApiFail(Fail::bad("Ask for up to 93 days at once, the first one first.")));
    }
    Ok(Json(app.calendar(&u, &Ask { kind, from, to, filter, hidden: yes("hidden") }).await?))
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
#[serde(deny_unknown_fields)]
struct NewShare {
    /// What it shows, such as `kind=premieres&genre=-news`.
    query: String,
    /// The end of its address. Without one it gets an address nobody can guess.
    #[serde(default)]
    ending: String,
    /// Show only what you're watching.
    #[serde(default)]
    only_mine: bool,
}

/// Share a page of your calendar with anyone who has its address.
#[utoipa::path(post, path = "/api/v1/shares", tag = "Calendar", request_body = NewShare, responses((status = 200, body = Address)))]
async fn make_share(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(s): Body<NewShare>) -> Answer<Address> {
    Ok(Json(Address { address: app.make_share(&u, &s.query, &s.ending, s.only_mine).await? }))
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
    /// The day you saw it. Now when left out.
    on: Option<String>,
}

/// Mark something as seen here. Only for people who haven't linked Trakt or Simkl.
#[utoipa::path(post, path = "/api/v1/titles/{id}/seen", tag = "Titles", request_body = Seen, responses((status = 204)))]
async fn saw(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(s): Body<Seen>) -> Done {
    let on = s.on.as_deref().map(day_of).transpose()?;
    app.saw(&u, id, s.season, s.episode, s.up_to, on).await?;
    DONE
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct Which {
    #[serde(default)]
    season: i64,
    #[serde(default)]
    episode: i64,
}

/// Take such a mark back.
#[utoipa::path(delete, path = "/api/v1/titles/{id}/seen", tag = "Titles", params(Which), responses((status = 204)))]
async fn unsaw(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Asked(w): Asked<Which>) -> Done {
    app.unsaw(&u, id, w.season, w.episode).await?;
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
