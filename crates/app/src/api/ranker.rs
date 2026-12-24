//! Boards of tiers.
//!
//! Every change can name the version of the board it was made against, and is refused when the
//! board has changed since. Without one it goes ahead with the board as it is.

use super::{Answer, Asked, Body, DONE, Done, Made};
use crate::{
    App,
    auth::{KeyUser, User},
    drawing::Look,
    error::{ApiFail, Fail, Res},
    links::Service,
    ranker::{Arranging, Backup, Board, BoardName, Question, Removed, RemovedTier, Rules, Seen, Turn},
    ratings::Seeded,
};
use axum::{
    Json,
    extract::{Path, State},
    http::header,
    response::IntoResponse,
};
use distrakkl_rules::place::{Answer as Say, Range};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, sync::Arc};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn routes() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::new()
        .routes(routes!(boards, make_board))
        .routes(routes!(restore))
        .routes(routes!(back_up_all))
        .routes(routes!(rankable))
        .routes(routes!(board, rename_board, remove_board))
        .routes(routes!(copy_board))
        .routes(routes!(back_up))
        .routes(routes!(markdown))
        .routes(routes!(picture))
        .routes(routes!(add_list))
        .routes(routes!(save_list, remove_list))
        .routes(routes!(move_list))
        .routes(routes!(add_tier))
        .routes(routes!(save_tier, remove_tier))
        .routes(routes!(move_tier))
        .routes(routes!(add_items, place_all))
        .routes(routes!(rank_as))
        .routes(routes!(collection))
        .routes(routes!(seed))
        .routes(routes!(usual_tiers))
        .routes(routes!(removed_tiers))
        .routes(routes!(restore_tier))
        .routes(routes!(removed))
        .routes(routes!(place, remove_item))
        .routes(routes!(restore_item))
        .routes(routes!(restore_items))
        .routes(routes!(question))
        .routes(routes!(arrange))
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct At {
    /// The version of the board you're changing, as it was when you read it.
    version: Option<i64>,
}

#[derive(Serialize, ToSchema)]
struct Changed {
    /// The board's version after the change.
    version: i64,
}

async fn at(app: &App, u: &User, id: i64, at: At) -> Res<Board> {
    let b = app.board(u, id).await?;
    if at.version.is_none_or(|v| v == b.version) { Ok(b) } else { Err(Fail::stale()) }
}

fn changed(version: i64) -> Answer<Changed> {
    Ok(Json(Changed { version }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Position {
    /// Counted from 0.
    position: usize,
}

/// Your boards.
#[utoipa::path(get, path = "/api/v1/boards", tag = "Ranker", responses((status = 200, body = Vec<BoardName>)))]
async fn boards(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<BoardName>> {
    Ok(Json(app.boards(&u).await?))
}

/// Make a board, with one list and the usual tiers.
#[utoipa::path(post, path = "/api/v1/boards", tag = "Ranker", request_body = Named, responses((status = 200, body = Made)))]
async fn make_board(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(n): Body<Named>) -> Answer<Made> {
    Ok(Json(Made { id: app.make_board(&u, &n.name, true).await? }))
}

#[derive(Serialize, ToSchema)]
struct Restored {
    id: i64,
    /// Titles that aren't known here and were left out.
    left_out: usize,
}

/// All your boards as backups. Restore them one at a time.
#[utoipa::path(get, path = "/api/v1/boards/backup", tag = "Ranker", responses((status = 200, body = Vec<Backup>)))]
async fn back_up_all(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Backup>> {
    Ok(Json(app.back_up_boards(&u).await?))
}

/// Make a board from a backup.
#[utoipa::path(post, path = "/api/v1/boards/restore", tag = "Ranker", request_body = Backup, responses((status = 200, body = Restored)))]
async fn restore(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(b): Body<Backup>) -> Answer<Restored> {
    let (id, left_out) = app.restore(&u, &b).await?;
    Ok(Json(Restored { id, left_out }))
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
struct SeenQuery {
    /// shows, seasons or films.
    what: String,
    /// Only what you last watched in this year.
    year: Option<i64>,
    /// Only what you've finished.
    #[serde(default)]
    finished: bool,
}

/// What you've watched and could rank.
#[utoipa::path(get, path = "/api/v1/rankable", tag = "Ranker", params(SeenQuery), responses((status = 200, body = Vec<Seen>)))]
async fn rankable(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Asked(q): Asked<SeenQuery>) -> Answer<Vec<Seen>> {
    if !["shows", "seasons", "films"].contains(&q.what.as_str()) {
        return Err(ApiFail(Fail::bad("Say what: shows, seasons or films.")));
    }
    Ok(Json(app.seen_titles(&u, &q.what, q.year, q.finished).await?))
}

/// A board with everything on it.
#[utoipa::path(get, path = "/api/v1/boards/{id}", tag = "Ranker", responses((status = 200, body = Board)))]
async fn board(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Board> {
    Ok(Json(app.board(&u, id).await?))
}

/// Rename a board.
#[utoipa::path(put, path = "/api/v1/boards/{id}/name", tag = "Ranker", params(("id" = i64, Path), At), request_body = Named, responses((status = 200, body = Changed)))]
async fn rename_board(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path(id): Path<i64>,
    Asked(v): Asked<At>,
    Body(n): Body<Named>,
) -> Answer<Changed> {
    changed(app.rename_board(&u, &at(&app, &u, id, v).await?, &n.name).await?)
}

/// Delete a board for good.
#[utoipa::path(delete, path = "/api/v1/boards/{id}", tag = "Ranker", responses((status = 204)))]
async fn remove_board(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.board(&u, id).await?;
    app.remove_board(&u, id).await?;
    DONE
}

/// Copy a board.
#[utoipa::path(post, path = "/api/v1/boards/{id}/copy", tag = "Ranker", request_body = Named, responses((status = 200, body = Made)))]
async fn copy_board(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(n): Body<Named>) -> Answer<Made> {
    Ok(Json(Made { id: app.copy_board(&u, &app.board(&u, id).await?, &n.name).await? }))
}

/// The board as a file that can be restored, here or elsewhere.
#[utoipa::path(get, path = "/api/v1/boards/{id}/backup", tag = "Ranker", responses((status = 200, body = Backup)))]
async fn back_up(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Backup> {
    Ok(Json(app.back_up(&app.board(&u, id).await?).await?))
}

/// The ranking as Markdown.
#[utoipa::path(get, path = "/api/v1/boards/{id}/markdown", tag = "Ranker", responses((status = 200, body = String, content_type = "text/markdown")))]
async fn markdown(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Result<impl IntoResponse, ApiFail> {
    Ok(([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], app.board(&u, id).await?.markdown()))
}

/// The ranking as a picture.
#[utoipa::path(get, path = "/api/v1/boards/{id}/lists/{list}/picture", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), Look), responses((status = 200, body = Vec<u8>, content_type = "image/jpeg")))]
async fn picture(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(look): Asked<Look>,
) -> Result<impl IntoResponse, ApiFail> {
    let b = app.board(&u, id).await?;
    if !b.lists.iter().any(|l| l.id == list) {
        return Err(Fail::missing("list").into());
    }
    Ok(([(header::CONTENT_TYPE, look.kind().0)], app.draw_board(&u, &b, list, &look).await?))
}

/// What ratings to use.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Ratings {
    service: Service,
    /// Only say what it would do.
    #[serde(default)]
    try_out: bool,
}

/// Put titles in a list by the ratings you gave them at a linked service: 10 in S, 9 in A, and so
/// on. What is ranked already never moves.
#[utoipa::path(post, path = "/api/v1/boards/{id}/lists/{list}/ratings", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), request_body = Ratings, responses((status = 200, body = Seeded)))]
async fn seed(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(r): Body<Ratings>,
) -> Answer<Seeded> {
    Ok(Json(app.seed(&u, &at(&app, &u, id, v).await?, list, r.service, !r.try_out).await?))
}

/// Add those of the tiers S to F that a list doesn't have.
#[utoipa::path(post, path = "/api/v1/boards/{id}/lists/{list}/usual-tiers", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), responses((status = 200, body = Changed)))]
async fn usual_tiers(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
) -> Answer<Changed> {
    changed(app.add_usual_tiers(&u, &at(&app, &u, id, v).await?, list).await?)
}

/// Tiers that were removed in the last 30 days.
#[utoipa::path(get, path = "/api/v1/boards/{id}/removed-tiers", tag = "Ranker", responses((status = 200, body = Vec<RemovedTier>)))]
async fn removed_tiers(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Vec<RemovedTier>> {
    Ok(Json(app.removed_tiers(&u, id).await?))
}

/// Put a removed tier back, with those of its titles that are still in the pool.
#[utoipa::path(post, path = "/api/v1/boards/{id}/tiers/{tier}/restore", tag = "Ranker", params(("id" = i64, Path), ("tier" = i64, Path), At), responses((status = 200, body = Changed)))]
async fn restore_tier(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, tier)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
) -> Answer<Changed> {
    changed(app.restore_tier(&u, &at(&app, &u, id, v).await?, tier).await?)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Several {
    titles: Vec<Pick>,
    /// Leave it out to put them back in the pool.
    tier: Option<i64>,
    /// How many others in the tier come before them. Leave it out for the end.
    position: Option<usize>,
    /// Take them off the board instead.
    #[serde(default)]
    remove: bool,
}

/// Rank several titles in a tier in the order given, put them back in the pool, or take them off.
#[utoipa::path(put, path = "/api/v1/boards/{id}/titles", tag = "Ranker", params(("id" = i64, Path), At), request_body = Several, responses((status = 200, body = Changed)))]
async fn place_all(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path(id): Path<i64>,
    Asked(v): Asked<At>,
    Body(s): Body<Several>,
) -> Answer<Changed> {
    let b = at(&app, &u, id, v).await?;
    let mut seen = HashSet::new();
    let which: Vec<_> = s.titles.iter().map(|p| (p.title, p.season)).filter(|k| seen.insert(*k)).collect();
    changed(if s.remove { app.remove_items(&u, &b, &which).await? } else { app.place_all(&u, &b, &which, s.tier, s.position).await? })
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct As {
    /// The season to rank, or 0 for the whole show.
    season: i64,
}

/// Rank one season instead of the whole show, or the other way round, in the same place.
#[utoipa::path(put, path = "/api/v1/boards/{id}/titles/{title}/{season}/as", tag = "Ranker", params(("id" = i64, Path), ("title" = i64, Path), ("season" = i64, Path), At), request_body = As, responses((status = 200, body = Changed)))]
async fn rank_as(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, title, season)): Path<(i64, i64, i64)>,
    Asked(v): Asked<At>,
    Body(a): Body<As>,
) -> Answer<Changed> {
    changed(app.rank_as(&u, &at(&app, &u, id, v).await?, title, season, a.season).await?)
}

/// The numbers of all films in the collection a film belongs to.
#[utoipa::path(get, path = "/api/v1/titles/{id}/collection", tag = "Titles", responses((status = 200, body = Vec<i64>)))]
async fn collection(State(app): State<Arc<App>>, KeyUser(_u): KeyUser, Path(id): Path<i64>) -> Answer<Vec<i64>> {
    Ok(Json(app.collection(id).await?))
}

/// Add a list with the usual tiers.
#[utoipa::path(post, path = "/api/v1/boards/{id}/lists", tag = "Ranker", params(("id" = i64, Path), At), request_body = Named, responses((status = 200, body = Made)))]
async fn add_list(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path(id): Path<i64>,
    Asked(v): Asked<At>,
    Body(n): Body<Named>,
) -> Answer<Made> {
    Ok(Json(Made { id: app.add_list(&u, &at(&app, &u, id, v).await?, &n.name).await? }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewList {
    name: String,
    /// Which titles of the pool it offers. Leave it out for all of them.
    #[serde(default)]
    rules: Rules,
}

/// Change a list's name and rules.
#[utoipa::path(put, path = "/api/v1/boards/{id}/lists/{list}", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), request_body = NewList, responses((status = 200, body = Changed)))]
async fn save_list(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(n): Body<NewList>,
) -> Answer<Changed> {
    changed(app.save_list(&u, &at(&app, &u, id, v).await?, list, &n.name, &n.rules).await?)
}

/// Remove a list. Its titles go back to the pool.
#[utoipa::path(delete, path = "/api/v1/boards/{id}/lists/{list}", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), responses((status = 200, body = Changed)))]
async fn remove_list(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
) -> Answer<Changed> {
    changed(app.remove_list(&u, &at(&app, &u, id, v).await?, list).await?)
}

/// Put a list in another place among the lists.
#[utoipa::path(put, path = "/api/v1/boards/{id}/lists/{list}/position", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), request_body = Position, responses((status = 200, body = Changed)))]
async fn move_list(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(p): Body<Position>,
) -> Answer<Changed> {
    changed(app.move_list(&u, &at(&app, &u, id, v).await?, list, p.position).await?)
}

/// Add a tier at the end of a list.
#[utoipa::path(post, path = "/api/v1/boards/{id}/lists/{list}/tiers", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), request_body = Named, responses((status = 200, body = Changed)))]
async fn add_tier(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(n): Body<Named>,
) -> Answer<Changed> {
    changed(app.add_tier(&u, &at(&app, &u, id, v).await?, list, &n.name).await?)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewTier {
    name: String,
    /// Such as `#ff7f7f`.
    colour: String,
}

/// Change a tier's name and colour.
#[utoipa::path(put, path = "/api/v1/boards/{id}/tiers/{tier}", tag = "Ranker", params(("id" = i64, Path), ("tier" = i64, Path), At), request_body = NewTier, responses((status = 200, body = Changed)))]
async fn save_tier(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, tier)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(n): Body<NewTier>,
) -> Answer<Changed> {
    changed(app.save_tier(&u, &at(&app, &u, id, v).await?, tier, &n.name, &n.colour).await?)
}

/// Remove a tier. Its titles go back to the pool.
#[utoipa::path(delete, path = "/api/v1/boards/{id}/tiers/{tier}", tag = "Ranker", params(("id" = i64, Path), ("tier" = i64, Path), At), responses((status = 200, body = Changed)))]
async fn remove_tier(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, tier)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
) -> Answer<Changed> {
    changed(app.remove_tier(&u, &at(&app, &u, id, v).await?, tier).await?)
}

/// Put a tier in another place within its list. The first is the best.
#[utoipa::path(put, path = "/api/v1/boards/{id}/tiers/{tier}/position", tag = "Ranker", params(("id" = i64, Path), ("tier" = i64, Path), At), request_body = Position, responses((status = 200, body = Changed)))]
async fn move_tier(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, tier)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(p): Body<Position>,
) -> Answer<Changed> {
    changed(app.move_tier(&u, &at(&app, &u, id, v).await?, tier, p.position).await?)
}

/// A show, a film, or one season of a show.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Pick {
    title: i64,
    /// Leave it out for a whole show or a film.
    #[serde(default)]
    season: i64,
}

#[derive(Serialize, ToSchema)]
struct Added {
    /// How many weren't on the board yet.
    added: usize,
}

/// Add titles to the pool. What is on the board already is left where it is.
#[utoipa::path(post, path = "/api/v1/boards/{id}/titles", tag = "Ranker", params(("id" = i64, Path), At), request_body = Vec<Pick>, responses((status = 200, body = Added)))]
async fn add_items(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path(id): Path<i64>,
    Asked(v): Asked<At>,
    Body(all): Body<Vec<Pick>>,
) -> Answer<Added> {
    let all: Vec<_> = all.iter().map(|p| (p.title, p.season)).collect();
    Ok(Json(Added { added: app.add_items(&u, &at(&app, &u, id, v).await?, &all).await? }))
}

/// What was taken off in the last 30 days.
#[utoipa::path(get, path = "/api/v1/boards/{id}/removed", tag = "Ranker", responses((status = 200, body = Vec<Removed>)))]
async fn removed(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Vec<Removed>> {
    Ok(Json(app.removed_items(&u, id).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Place {
    /// Leave it out to put the title back in the pool.
    tier: Option<i64>,
    /// Its place in the tier, counted from 0. The end when left out.
    position: Option<usize>,
}

/// Rank a title, or put it back in the pool. The season is 0 for a whole show or a film.
#[utoipa::path(put, path = "/api/v1/boards/{id}/titles/{title}/{season}", tag = "Ranker", params(("id" = i64, Path), ("title" = i64, Path), ("season" = i64, Path), At), request_body = Place, responses((status = 200, body = Changed)))]
async fn place(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, title, season)): Path<(i64, i64, i64)>,
    Asked(v): Asked<At>,
    Body(p): Body<Place>,
) -> Answer<Changed> {
    changed(app.place(&u, &at(&app, &u, id, v).await?, title, season, p.tier, p.position).await?)
}

/// Take a title off the board. It can be put back for 30 days.
#[utoipa::path(delete, path = "/api/v1/boards/{id}/titles/{title}/{season}", tag = "Ranker", params(("id" = i64, Path), ("title" = i64, Path), ("season" = i64, Path), At), responses((status = 200, body = Changed)))]
async fn remove_item(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, title, season)): Path<(i64, i64, i64)>,
    Asked(v): Asked<At>,
) -> Answer<Changed> {
    changed(app.remove_item(&u, &at(&app, &u, id, v).await?, title, season).await?)
}

/// Put back a title that was taken off.
#[utoipa::path(post, path = "/api/v1/boards/{id}/titles/{title}/{season}/restore", tag = "Ranker", params(("id" = i64, Path), ("title" = i64, Path), ("season" = i64, Path), At), responses((status = 200, body = Changed)))]
async fn restore_item(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, title, season)): Path<(i64, i64, i64)>,
    Asked(v): Asked<At>,
) -> Answer<Changed> {
    changed(app.restore_item(&u, &at(&app, &u, id, v).await?, title, season).await?)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Back {
    titles: Vec<Pick>,
}

/// Put back several titles that were taken off. Those that are on the board again are left alone.
#[utoipa::path(post, path = "/api/v1/boards/{id}/titles/restore", tag = "Ranker", params(("id" = i64, Path), At), request_body = Back, responses((status = 200, body = Changed)))]
async fn restore_items(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path(id): Path<i64>,
    Asked(v): Asked<At>,
    Body(s): Body<Back>,
) -> Answer<Changed> {
    let mut seen = HashSet::new();
    let which: Vec<_> = s.titles.iter().map(|p| (p.title, p.season)).filter(|k| seen.insert(*k)).collect();
    changed(app.restore_items(&u, &at(&app, &u, id, v).await?, &which).await?)
}

#[derive(Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Reply {
    Better,
    Worse,
    /// Too close to call: directly after the other.
    Same,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Compare {
    title: i64,
    #[serde(default)]
    season: i64,
    /// Start within this tier.
    tier: Option<i64>,
    /// `low` and `high` from the last answer. Leave both out to begin.
    low: Option<usize>,
    high: Option<usize>,
    /// Whether the title is better or worse than the one it was compared with.
    answer: Option<Reply>,
}

/// Find a title's place in a list by comparing it with others. Begin without an answer, then send
/// each answer with the `low` and `high` you were given. When its place is found the title is put
/// there, and `against` is empty.
#[utoipa::path(post, path = "/api/v1/boards/{id}/lists/{list}/compare", tag = "Ranker", params(("id" = i64, Path), ("list" = i64, Path), At), request_body = Compare, responses((status = 200, body = Question)))]
async fn question(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, list)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(c): Body<Compare>,
) -> Answer<Question> {
    let b = at(&app, &u, id, v).await?;
    let l = b.lists.iter().find(|l| l.id == list).ok_or_else(|| Fail::missing("list"))?;
    let range = match (c.low, c.high, c.tier) {
        (Some(low), Some(high), _) => Some(Range { low, high }),
        (_, _, Some(t)) => Some(App::span(l, t, (c.title, c.season))),
        _ => None,
    };
    let q = app.question(&b, list, c.title, c.season, range)?;
    let say = c.answer.map(|a| match a {
        Reply::Better => Say::Better,
        Reply::Worse => Say::Worse,
        Reply::Same => Say::Same,
    });
    if say.is_none() && q.against.is_some() {
        return Ok(Json(q));
    }
    Ok(Json(match app.answer(&u, &b, list, &q, c.tier, say).await? {
        Some(r) => app.question(&b, list, c.title, c.season, Some(r))?,
        None => Question { against: None, left: 0, ..q },
    }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Arrange {
    /// Leave everything out to get the next question.
    answer: Option<Turn>,
    /// The title the answer is about.
    title: Option<i64>,
    #[serde(default)]
    season: i64,
    /// `low` and `high` from the question.
    low: Option<usize>,
    high: Option<usize>,
}

/// Put one tier in order by comparing its titles with each other. Begin with an empty object, then
/// send each answer with the `title`, `season`, `low` and `high` of the question. Nothing leaves the
/// tier, and what is in order stays so when you stop and come back.
#[utoipa::path(post, path = "/api/v1/boards/{id}/tiers/{tier}/arrange", tag = "Ranker", params(("id" = i64, Path), ("tier" = i64, Path), At), request_body = Arrange, responses((status = 200, body = Arranging)))]
async fn arrange(
    State(app): State<Arc<App>>,
    KeyUser(u): KeyUser,
    Path((id, tier)): Path<(i64, i64)>,
    Asked(v): Asked<At>,
    Body(a): Body<Arrange>,
) -> Answer<Arranging> {
    let b = at(&app, &u, id, v).await?;
    let range = a.low.zip(a.high).map(|(low, high)| Range { low, high });
    let Some(turn) = a.answer else { return Ok(Json(app.arranging(&b, tier, range)?)) };
    let more = app.arrange(&u, &b, tier, a.title.map(|t| (t, a.season)), range, turn).await?;
    let b = if more.is_some() { b } else { app.board(&u, id).await? };
    Ok(Json(app.arranging(&b, tier, more)?))
}
