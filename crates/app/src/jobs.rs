//! Work done in the background: fetching what services know, and tidying up.
//!
//! When each job is due is kept in the database, so restarting neither skips nor repeats one. Only
//! facts for everybody are fetched here. Reading a person's own history is started by their visits.

use crate::{
    App,
    error::{Fail, Res},
    facts::source,
    ids::now,
    sources::simkl,
    titles::Found,
};
use distrakkl_rules::day;
use distrakkl_store::{Stmt, vals};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::task::JoinSet;

const HOUR: i64 = 3_600;

/// Name, and how often it runs.
pub const JOBS: &[(&str, i64)] = &[
    ("Simkl calendar", 6 * HOUR),
    ("Trakt calendar", 6 * HOUR),
    ("TMDB changes", 12 * HOUR),
    ("TMDB calendar", 24 * HOUR),
    ("TMDB details", 10 * 60),
    ("Network logos", 10 * 60),
    ("Shows at linked services", 10 * 60),
    ("Emails people asked for", 15 * 60),
    ("Email", 60),
    ("Webhooks", 60),
    ("New titles for webhooks", 30 * 60),
    ("Watchlists", 5 * 60),
    ("Tidying up", 24 * HOUR),
];

/// How long ago a password from the previous version must have been brought over to be deleted.
const PASSWORD_LIFE: i64 = 90 * 86_400;

fn today() -> i64 {
    now().div_euclid(86_400)
}

impl App {
    /// Fetching can take minutes, and what people are waiting for shouldn't have to, so the two go on side by side.
    pub async fn run_jobs(self: Arc<Self>) {
        let (mail, rest): (Vec<_>, Vec<&(&str, i64)>) =
            JOBS.iter().partition(|j| ["Email", "Emails people asked for", "Watchlists"].contains(&j.0));
        // Nobody knows how slow the addresses are that people enter for their webhooks.
        let (hooks, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|j| j.0 == "Webhooks");
        tokio::join!(self.clone().run_lane(mail), self.clone().run_lane(hooks), self.run_lane(rest));
    }

    async fn run_lane(self: Arc<Self>, jobs: Vec<&(&'static str, i64)>) {
        for (name, _) in &jobs {
            let sql = "INSERT INTO job (name, due, ran, failed, note) SELECT ?, 0, 0, 0, '' FROM (SELECT 1 AS one) AS x WHERE NOT EXISTS (SELECT 1 FROM job WHERE name = ?)";
            if let Err(e) = self.db.run(Stmt::new(sql, vals![*name, *name])).await {
                tracing::error!("the job list couldn't be written: {e}");
            }
        }
        loop {
            // Listening from here on, so that a call during the work isn't missed.
            let woken = self.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            for (name, every) in &jobs {
                let due = self.db.count("SELECT COUNT(*) FROM job WHERE name = ? AND due <= ?", &vals![*name, now()]).await;
                if due.unwrap_or(0) == 0 {
                    continue;
                }
                let started = now();
                // Anything that makes it earlier from here on is asking for another run after this
                // one. Should the app stop half-way, it is tried again within the hour.
                let again = started + (*every).min(HOUR);
                let sql = "UPDATE job SET due = ? WHERE name = ?";
                if let Err(e) = self.db.run(Stmt::new(sql, vals![again, *name])).await {
                    tracing::error!("a job couldn't be started: {e}");
                    continue;
                }
                let (app, which) = (self.clone(), *name);
                // On its own, so that one that breaks doesn't take the others with it.
                let done = tokio::spawn(async move { app.job(which).await })
                    .await
                    .unwrap_or_else(|e| Err(Fail::new(500, "That stopped unexpectedly.").detail(e)));
                let (failed, note, wait) = match done {
                    Ok(note) => (0, note, *every),
                    Err(f) => {
                        f.log();
                        // Tried again before long, but not so soon as to bother a service in trouble.
                        (1, f.message, (*every).min(HOUR))
                    }
                };
                if note != "Nothing to do" {
                    tracing::info!(job = name, seconds = now() - started, "{note}");
                }
                let sql = "UPDATE job SET due = CASE WHEN due < ? THEN due ELSE ? END, ran = ?, failed = CASE WHEN ? = 1 THEN failed + 1 ELSE 0 END, note = ? WHERE name = ?";
                if let Err(e) = self.db.run(Stmt::new(sql, vals![again, now() + wait, now(), failed, note, *name])).await {
                    tracing::error!("a job's result couldn't be saved: {e}");
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
            // Something can be wanted at a certain second. One that is late already gets its breath.
            let mut next = 30;
            for (name, _) in &jobs {
                if let Ok(Some(r)) = self.db.row("SELECT due FROM job WHERE name = ?", &vals![*name]).await {
                    next = next.min(r.int(0) - now());
                }
            }
            tokio::select! {
                _ = woken => {}
                _ = tokio::time::sleep(Duration::from_secs(next.max(1) as u64)) => {}
            }
        }
    }

    /// Has a job run no later than this, and leaves it alone when it is due sooner.
    pub async fn run_by(&self, name: &str, when: i64) -> Res<()> {
        if self.db.run(Stmt::new("UPDATE job SET due = ? WHERE name = ? AND due > ?", vals![when, name, when])).await? > 0 {
            self.wake.notify_waiters();
        }
        Ok(())
    }

    pub async fn run_soon(&self, name: &str) -> Res<()> {
        if self.db.run(Stmt::new("UPDATE job SET due = 0 WHERE name = ?", vals![name])).await? == 0 && !JOBS.iter().any(|j| j.0 == name) {
            return Err(Fail::missing("job"));
        }
        self.wake.notify_waiters();
        Ok(())
    }

    async fn job(self: Arc<Self>, name: &str) -> Res<String> {
        match name {
            "Simkl calendar" => self.simkl_calendar().await,
            "Trakt calendar" => self.trakt_calendar().await,
            "TMDB changes" => self.tmdb_changed().await,
            "TMDB calendar" => self.tmdb_calendar().await,
            "TMDB details" => self.describe_some(600).await,
            "Network logos" => self.look_at_logos().await,
            "Shows at linked services" => self.find_listings().await,
            "Emails people asked for" => self.send_letters().await,
            "Email" => self.send_queued().await,
            "Webhooks" => self.send_hooks().await,
            "New titles for webhooks" => self.find_new_for_hooks().await,
            "Watchlists" => self.send_watchlists().await,
            _ => self.tidy().await,
        }
    }

    async fn simkl_calendar(&self) -> Res<String> {
        if self.setting("no_simkl_calendar").is_some() {
            return Ok("Nothing to do".into());
        }
        let this = day::month_of(today());
        let (mut titles, mut episodes, mut gone) = (0, 0, 0);
        // Last month too, because episodes are still corrected just after they air.
        for month in this - 1..=this + 3 {
            let (tv, anime) = (self.simkl_file(month, "tv").await?, self.simkl_file(month, "anime").await?);
            let mut found = vec![];
            for (file, is_anime) in [(&tv, false), (&anime, true)] {
                if let Some(f) = file {
                    found.extend(simkl::read(f, is_anime, false));
                }
            }
            let whole = tv.is_some() && anime.is_some();
            drop((tv, anime));
            let ids = self.store(&found, false).await?;
            if whole {
                gone += self.drop_unlisted(source::SIMKL, day::month_start(month), day::month_start(month + 1) - 1, &found, &ids).await?;
            }
            if let Some(f) = self.simkl_file(month, "movie_release").await? {
                let films = simkl::read(&f, false, true);
                self.store(&films, false).await?;
                titles += films.len();
            }
            titles += found.len();
            episodes += found.iter().map(|f| f.airings.len()).sum::<usize>();
        }
        Ok(format!("Read {episodes} episodes of {titles} titles; {gone} no longer listed"))
    }

    async fn trakt_calendar(&self) -> Res<String> {
        if self.setting("trakt_client_id").is_none() {
            return Ok("Nothing to do".into());
        }
        let (mut episodes, mut gone) = (0, 0);
        for week in -1..8 {
            let from = today() + week * 7;
            let found = self.trakt_week(from).await?;
            let ids = self.store(&found, false).await?;
            // Trakt's days are counted in UTC, so the edges of the week are left alone.
            gone += self.drop_unlisted(source::TRAKT, from + 1, from + 5, &found, &ids).await?;
            episodes += found.iter().map(|f| f.airings.len()).sum::<usize>();
        }
        Ok(format!("Read {episodes} episodes; {gone} no longer listed"))
    }

    /// Removes episodes only this service told us about, and no longer lists for these days.
    async fn drop_unlisted(&self, from: i64, first: i64, last: i64, found: &[Found], ids: &[Option<i64>]) -> Res<usize> {
        let listed: HashSet<(i64, i64, i64)> = found
            .iter()
            .zip(ids)
            .filter_map(|(f, id)| Some((f, (*id)?)))
            .flat_map(|(f, id)| f.airings.iter().map(move |a| (id, a.season, a.number)))
            .collect();
        // A season TMDB lists in full is TMDB's to change.
        let sql = "SELECT a.title, a.season, a.number FROM airing a WHERE a.source = ? AND a.day BETWEEN ? AND ? AND NOT EXISTS (SELECT 1 FROM season s WHERE s.title = a.title AND s.number = a.season)";
        let there = self.db.rows(sql, &vals![from, first, last]).await?;
        let gone: Vec<Stmt> = there
            .iter()
            .filter(|r| !listed.contains(&(r.int(0), r.int(1), r.int(2))))
            .map(|r| Stmt::new("DELETE FROM airing WHERE title = ? AND season = ? AND number = ?", vals![r.int(0), r.int(1), r.int(2)]))
            .collect();
        // Losing half of everything at once is a fault at their end, not a change of schedule.
        if gone.len() * 2 > there.len() && gone.len() > 200 {
            return Err(Fail::new(502, "A calendar came back with far less in it than before, so nothing was removed."));
        }
        for part in gone.chunks(200) {
            self.db.batch(part).await?;
        }
        Ok(gone.len())
    }

    async fn tmdb_changed(&self) -> Res<String> {
        if self.setting("tmdb_api_key").is_none() {
            return Ok("Nothing to do".into());
        }
        let mut n = 0;
        for movie in [false, true] {
            let changed = self.tmdb_changes(movie, today() - 1).await?;
            for part in changed.chunks(self.db.max_values().min(500) - 1) {
                // Only what somebody could see soon, or already follows.
                let sql = format!(
                    "UPDATE title SET described = 1 WHERE described > 1 AND id IN (SELECT title FROM title_ref WHERE source = 'tmdb' AND movie = ? AND ref IN ({}))",
                    crate::titles::marks(part.len())
                );
                let mut args = vals![movie].to_vec();
                args.extend(part.iter().map(|r| r.into()));
                n += self.db.run(Stmt::new(sql, args)).await?;
            }
        }
        Ok(format!("{n} titles have news"))
    }

    /// Finds titles that no other calendar told us about, and how well known the films are.
    async fn tmdb_calendar(&self) -> Res<String> {
        if self.setting("tmdb_api_key").is_none() {
            return Ok("Nothing to do".into());
        }
        let region = self.setting("region").unwrap_or("US".into()).to_uppercase();
        let mut new = 0;
        for on in day::month_start(day::month_of(today())).min(today() - 1)..today() + 60 {
            for movie in [false, true] {
                let found: Vec<Found> =
                    self.tmdb_on(movie, on, &region).await?.iter().map(|r| crate::sources::tmdb::brief(r, movie)).collect();
                let refs: HashSet<_> = found.iter().flat_map(|f| f.refs.clone()).map(|(s, r)| (s, movie, r)).collect();
                let known = self.known(&refs).await?;
                let (mut fresh, mut noted) = (vec![], vec![]);
                for f in found {
                    let id = f.refs.iter().find_map(|(s, r)| known.get(&(s.to_string(), movie, r.clone())));
                    match (id, f.facts.as_ref().and_then(|x| x.popularity)) {
                        (None, _) => fresh.push(f),
                        (Some(id), Some(p)) if movie => {
                            noted.push(Stmt::new("UPDATE title SET popularity = ? WHERE id = ?", vals![p, *id]))
                        }
                        _ => {}
                    }
                }
                for part in noted.chunks(200) {
                    self.db.batch(part).await?;
                }
                new += self.store(&fresh, false).await?.iter().flatten().count();
            }
        }
        self.wake.notify_waiters();
        Ok(format!("Found {new} new titles"))
    }

    /// Fetches full descriptions for the titles that need one most.
    async fn describe_some(self: Arc<Self>, most: i64) -> Res<String> {
        // What TMDB doesn't have never gets more than the other services said. Until that is noted,
        // filters wait for the rest and let it through. Should TMDB get it one day, it's still due.
        let sql = "UPDATE title SET described = 2 WHERE described <= 1 AND services <> 0 AND NOT EXISTS (SELECT 1 FROM title_ref r WHERE r.title = title.id AND r.source = 'tmdb')";
        self.db.run(Stmt::new(sql, vals![])).await?;
        if self.setting("tmdb_api_key").is_none() {
            return Ok("Nothing to do".into());
        }
        let (d, started) = (today(), now());
        // TMDB's terms allow keeping its information for six months, so everything is renewed before that.
        // First what no service has described and what people follow, then what is on soon, then the rest that was never described.
        let sql = "SELECT t.id, t.movie, MIN(r.ref) FROM title t JOIN title_ref r ON r.title = t.id AND r.source = 'tmdb' AND r.movie = t.movie
            WHERE t.described <= 1 OR t.described < ? OR (t.described < ? AND t.status <> 'ended' AND (t.id IN (SELECT title FROM tracked) OR t.id IN (SELECT title FROM airing WHERE day BETWEEN ? AND ?)))
            GROUP BY t.id, t.movie, t.services, t.described, t.popularity
            ORDER BY CASE WHEN t.services = 0 OR t.id IN (SELECT title FROM tracked) THEN 0 WHEN t.id IN (SELECT title FROM airing WHERE number = 1 AND day BETWEEN ? AND ?) THEN 1 WHEN t.id IN (SELECT title FROM airing WHERE day BETWEEN ? AND ?) THEN 2 WHEN t.popularity IS NULL AND t.id IN (SELECT title FROM movie_release WHERE day BETWEEN ? AND ?) THEN 2 ELSE 3 END, t.described
            LIMIT ?";
        let args = vals![started - 150 * 86_400, started - 7 * 86_400, d - 2, d + 30, d - 14, d + 45, d - 14, d + 45, d - 31, d + 45, most];
        let due: Vec<(i64, bool, String)> =
            self.db.rows(sql, &args).await?.into_iter().map(|mut r| (r.int(0), r.flag(1), r.take(2))).collect();
        if due.is_empty() {
            return Ok("Nothing to do".into());
        }
        let (total, mut done) = (due.len(), 0);
        for part in due.chunks(60) {
            let mut work = JoinSet::new();
            for (id, movie, number) in part.iter().cloned() {
                let app = self.clone();
                work.spawn(async move { (id, app.tmdb_title(movie, &number, None).await) });
            }
            let mut found = vec![];
            while let Some(r) = work.join_next().await {
                match r {
                    Ok((_, Ok(Some(f)))) => found.push(f),
                    // TMDB removed it. Asking again every ten minutes won't bring it back.
                    Ok((id, Ok(None))) => {
                        self.db.run(Stmt::new("UPDATE title SET described = ? WHERE id = ?", vals![now(), id])).await?;
                    }
                    Ok((_, Err(f))) => return Err(f),
                    Err(e) => return Err(Fail::new(500, "Fetching details stopped half-way.").detail(e)),
                }
            }
            done += found.len();
            self.store(&found, true).await?;
            // Descriptions are looked up by any of a title's numbers, and could land on another copy of it.
            for (id, ..) in part {
                self.db.run(Stmt::new("UPDATE title SET described = ? WHERE id = ? AND described < ?", vals![now(), *id, started])).await?;
            }
        }
        if total as i64 == most {
            self.run_soon("TMDB details").await?;
        }
        Ok(format!("Described {done} titles"))
    }

    async fn tidy(&self) -> Res<String> {
        let mut steps = vec![
            Stmt::new("DELETE FROM session WHERE expires < ?", vals![now()]),
            Stmt::new("DELETE FROM ticket WHERE expires < ?", vals![now()]),
            // Titles taken off a ranking can be put back for 30 days.
            Stmt::new("DELETE FROM board_item WHERE removed < ?", vals![now() - 30 * 86_400]),
            Stmt::new("DELETE FROM tier WHERE removed < ?", vals![now() - 30 * 86_400]),
            Stmt::new("DELETE FROM hook_send WHERE at < ?", vals![now() - 7 * 86_400]),
            // Nobody waits for what is new in a month that is long over.
            Stmt::new("DELETE FROM known WHERE month > 0 AND month < ?", vals![day::month_of(today()) - 3]),
        ];
        let moved: i64 = self.note("moved").await?.and_then(|v| v.parse().ok()).unwrap_or(i64::MAX);
        self.remind_if_due(moved.saturating_add(PASSWORD_LIFE)).await?;
        if now().saturating_sub(moved) > PASSWORD_LIFE {
            steps.push(Stmt::new("UPDATE person SET old_password = NULL WHERE old_password IS NOT NULL", vals![]));
        }
        let n: u64 = self.db.batch(&steps).await?.iter().sum();
        Ok(format!("Removed {n} old rows"))
    }
}
