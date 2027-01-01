//! Distrakt: the monthly tracker and its posts.

use super::{Answer, Asked, Body, DONE, Done, month_of};
use crate::{
    App,
    auth::KeyUser,
    backup::Tracker,
    distrakt::{Moment, Month, When, Written},
    error::{ApiFail, Fail},
};
use axum::{
    Json,
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use distrakkl_rules::{day, post::Layout};
use serde::Deserialize;
use std::sync::Arc;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn routes() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::new()
        .routes(routes!(months))
        .routes(routes!(month))
        .routes(routes!(posts))
        .routes(routes!(change))
        .routes(routes!(drop_line))
        .routes(routes!(fill))
        .routes(routes!(emoji_picture))
        .routes(routes!(back_up, restore))
        .routes(routes!(layout, save_layout, usual_layout))
}

/// The months you have a record of, latest first.
#[utoipa::path(get, path = "/api/v1/months", tag = "Distrakt", responses((status = 200, body = Vec<String>)))]
async fn months(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<String>> {
    Ok(Json(app.months(u.id).await?.into_iter().map(day::month_name).collect()))
}

/// A month of your tracker. For the current one, linked accounts are read first when that's due.
#[utoipa::path(get, path = "/api/v1/months/{month}", tag = "Distrakt", responses((status = 200, body = Month)))]
async fn month(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(m): Path<String>) -> Answer<Month> {
    app.read_history_soon(&u).await?;
    Ok(Json(app.month(&u, month_of(&m)?).await?))
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct Length {
    /// Allow 4,000 characters in each message instead of 2,000. Your own setting when left out.
    nitro: Option<bool>,
}

/// The posts for a month, each cut into messages that fit in Discord.
#[utoipa::path(get, path = "/api/v1/months/{month}/posts", tag = "Distrakt", params(("month" = String, Path), Length), responses((status = 200, body = Vec<Written>)))]
async fn posts(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(m): Path<String>, Asked(l): Asked<Length>) -> Answer<Vec<Written>> {
    let month = app.month(&u, month_of(&m)?).await?;
    let link = app.post_link(&u, month.number).await?;
    let layout = u.prefs.layout.clone().unwrap_or_default();
    Ok(Json(app.posts(&u, &month, &layout, l.nitro.unwrap_or(u.prefs.nitro), link.as_deref())?))
}

#[derive(Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
enum What {
    /// Put it on your list.
    Track,
    /// Take it off, and don't ask about it again.
    Drop,
    /// Start it again. Only what you see from now on counts.
    WatchAgain,
    /// Give up on it.
    Abandon,
    /// Put it off: into the Backlog, and out of your months and posts. A film has season 0.
    Backlog,
    /// Take it out of the Backlog, back to your list.
    BringBack,
    /// Carry on with one you gave up on.
    Resume,
    /// File a finished season under the month it was finished in, although that has no record.
    File,
    /// Mark the next episode as seen.
    SawNext,
    /// Leave the question about it for next month.
    NotNow,
    /// Mark it as finished, whatever was counted: in `month`, or this month when left out.
    FinishedIn,
    /// Take that back, and put it on your list again.
    NotFinished,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Change {
    what: What,
    title: i64,
    season: i64,
    /// For resume, the month you gave up on it in. For finished-in and not-finished, the month it
    /// is written under. This month when left out.
    month: Option<String>,
    /// Only for watch-again: the day you started, such as 2026-12-01. When left out, what you saw
    /// since you finished it counts.
    since: Option<String>,
    /// Only for saw-next: when you saw it.
    #[serde(default)]
    when: When,
}

/// Do something with a season on your list.
#[utoipa::path(post, path = "/api/v1/tracker", tag = "Distrakt", request_body = Change, responses((status = 204)))]
async fn change(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(c): Body<Change>) -> Done {
    let (t, s) = (c.title, c.season);
    let month = || c.month.as_deref().map_or(Ok(day::month_of(u.today())), month_of);
    match c.what {
        What::Track => app.watch(&u, t, Some(s), true).await?,
        What::Drop => app.drop_season(&u, t, s).await?,
        What::WatchAgain => {
            let since = c.since.as_deref().map(super::day_of).transpose()?.map(|d| day::begins(d, &u.zone));
            app.watch_again(&u, t, s, since).await?
        }
        What::Abandon => app.abandon(&u, t, s).await?,
        What::Backlog => app.put_off(&u, t, s).await?,
        What::BringBack => app.bring_back(&u, t, s).await?,
        What::Resume => app.resume(&u, month()?, t, s).await?,
        What::File => app.file(&u, t, s).await?,
        What::SawNext => app.saw_next(&u, t, s, Moment::When(c.when)).await?,
        What::NotNow => app.not_now(&u, t, s).await?,
        What::FinishedIn => app.file_in(&u, t, s, month()?).await?,
        What::NotFinished => app.not_finished(&u, month()?, t, s).await?,
    }
    DONE
}

/// Add to a month that is over what your watch history says you finished and started in it. The
/// answer is how many lines that made.
#[utoipa::path(post, path = "/api/v1/months/{month}/fill", tag = "Distrakt", responses((status = 200, body = usize)))]
async fn fill(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(m): Path<String>) -> Answer<usize> {
    Ok(Json(app.fill(&u, month_of(&m)?).await?))
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct Network {
    /// Its name, such as BBC One.
    network: String,
}

/// A network's logo as a square PNG that Discord takes as an emoji.
#[utoipa::path(get, path = "/api/v1/emoji", tag = "Distrakt", params(Network), responses((status = 200, content_type = "image/png", body = [u8])))]
async fn emoji_picture(State(app): State<Arc<App>>, _: KeyUser, Asked(n): Asked<Network>) -> Result<Response, ApiFail> {
    Ok(([(header::CONTENT_TYPE, "image/png")], app.emoji_picture(&n.network).await?).into_response())
}

/// Remove one line from a month's record. `part` is new, returning, completed, abandoned or movies.
#[utoipa::path(delete, path = "/api/v1/months/{month}/{part}/{title}/{season}", tag = "Distrakt", responses((status = 204)))]
async fn drop_line(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((m, part, title, season)): Path<(String, String, i64, i64)>,
) -> Done {
    if !["new", "returning", "completed", "abandoned", "movies"].contains(&part.as_str()) {
        return Err(Fail::missing("part of a month").into());
    }
    app.drop_line(&u, month_of(&m)?, title, season, &part).await?;
    DONE
}

/// Your list, every month's record, what you've watched and hidden, and how your posts look.
#[utoipa::path(get, path = "/api/v1/tracker/backup", tag = "Distrakt", responses((status = 200, body = Tracker)))]
async fn back_up(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Tracker> {
    Ok(Json(app.back_up_tracker(&u).await?))
}

/// Replace all of that by a backup. What is read from linked accounts stays. The answer names
/// titles that couldn't be found.
#[utoipa::path(put, path = "/api/v1/tracker/backup", tag = "Distrakt", request_body = Tracker, responses((status = 200, body = Vec<String>)))]
async fn restore(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(t): Body<Tracker>) -> Answer<Vec<String>> {
    Ok(Json(app.restore_tracker(&u, &t).await?))
}

/// How your posts are written.
#[utoipa::path(get, path = "/api/v1/layout", tag = "Distrakt", responses((status = 200, body = Object)))]
async fn layout(KeyUser(u): KeyUser) -> Json<Layout> {
    Json(u.prefs.layout.unwrap_or_default())
}

/// Change how your posts are written: send back what reading it gives, with your changes.
#[utoipa::path(put, path = "/api/v1/layout", tag = "Distrakt", request_body = Object, responses((status = 204)))]
async fn save_layout(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(l): Body<Layout>) -> Done {
    app.save_layout(&u, l).await?;
    DONE
}

/// Write your posts the usual way again.
#[utoipa::path(delete, path = "/api/v1/layout", tag = "Distrakt", responses((status = 204)))]
async fn usual_layout(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Done {
    app.save_layout(&u, Layout::default()).await?;
    DONE
}
