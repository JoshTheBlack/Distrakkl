//! Seasons listed twice. When a show that ended comes back as a new one, Simkl may list the new
//! season under the old show as well, so its premiere would be in the calendar two times.

use crate::{App, error::Res, facts::source, ids::now};
use distrakkl_store::{Db, vals};
use std::{collections::HashSet, sync::Arc};

/// How far apart, in days, the two may start. Services disagree about the exact day.
const APART: i64 = 7;

/// Seasons as title and number.
pub type Seasons = HashSet<(i64, i64)>;

/// Seasons that really are another show's: of a show that is over, listed by Simkl alone, later
/// than any TMDB knows, and starting along with a season of a newer show by the same name. All of
/// that has to hold, so one that TMDB or Trakt lists after all comes back by itself.
async fn find(db: &Db) -> Res<Seasons> {
    let sql = "SELECT DISTINCT d.title, d.season
        FROM (SELECT title, season, MIN(day) AS day FROM airing WHERE season > 1 GROUP BY title, season HAVING MIN(source) = ? AND MAX(source) = ?) d
        JOIN title t ON t.id = d.title AND t.movie = 0 AND t.status IN ('ended', 'cancelled') AND t.sort <> ''
        JOIN title o ON o.sort = t.sort AND o.name = t.name AND o.country = t.country AND o.movie = 0 AND o.year > t.year
        JOIN airing a ON a.title = o.id AND a.season > 0 AND a.number = 1 AND a.day BETWEEN d.day - ? AND d.day + ?
        WHERE EXISTS (SELECT 1 FROM season s WHERE s.title = d.title AND s.number > 0 AND s.episodes > 0)
        AND NOT EXISTS (SELECT 1 FROM season s WHERE s.title = d.title AND s.number >= d.season AND s.episodes > 0)";
    let rows = db.rows(sql, &vals![source::SIMKL, source::SIMKL, APART, APART]).await?;
    Ok(rows.iter().map(|r| (r.int(0), r.int(1))).collect())
}

impl App {
    async fn doubles(&self) -> Res<Arc<Seasons>> {
        let known = || self.doubles.lock().unwrap_or_else(|e| e.into_inner());
        let (at, all) = known().clone();
        if now() - at < 600 {
            return Ok(all);
        }
        let all = Arc::new(find(&self.db).await?);
        *known() = (now(), all.clone());
        Ok(all)
    }

    /// Seasons to leave out of someone's calendar because they are there under another show. One
    /// they follow or have seen some of stays.
    pub async fn doubles_for(&self, person: i64) -> Res<Arc<Seasons>> {
        let all = self.doubles().await?;
        if all.is_empty() {
            return Ok(all);
        }
        let titles: Vec<i64> = all.iter().map(|s| s.0).collect();
        // The person is a number of ours, not text from outside, so it can be written in.
        let mut own = Seasons::new();
        for from in ["tracked WHERE state <> 'dismissed' AND", "play WHERE"] {
            let sql = format!("SELECT DISTINCT title, season FROM {from} person = {person} AND title IN ({{}})");
            own.extend(self.about(&sql, &titles).await?.iter().map(|r| (r.int(0), r.int(1))));
        }
        Ok(if all.is_disjoint(&own) { all } else { Arc::new(all.difference(&own).copied().collect()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use distrakkl_store::Stmt;

    #[tokio::test]
    async fn only_a_season_that_is_another_shows_is_a_double() {
        let dir = std::env::temp_dir().join(format!("distrakkl-doubles-{}", crate::ids::next()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::connect(&format!("sqlite:{}", dir.join("t.db").display())).await.unwrap();
        db.create_schema().await.unwrap();
        let run = async |sql: &str| db.run(Stmt::new(sql.to_string(), vec![])).await.unwrap();
        let show = async |id: i64, year: i64, status: &str| {
            let columns: Vec<_> = distrakkl_store::schema::TABLES.iter().find(|t| t.name == "title").unwrap().columns.iter().collect();
            let values = columns.iter().map(|c| match c.0 {
                "id" => id.to_string(),
                "year" => year.to_string(),
                "status" => format!("'{status}'"),
                "name" => "'Beach'".into(),
                "sort" => "'beach'".into(),
                "country" => "'us'".into(),
                "movie" => "0".into(),
                _ if format!("{:?}", c.1).contains("Int") => "0".into(),
                _ => "''".into(),
            });
            let names: Vec<_> = columns.iter().map(|c| c.0).collect();
            run(&format!("INSERT INTO title ({}) VALUES ({})", names.join(", "), values.collect::<Vec<_>>().join(", "))).await;
        };
        let airs = async |title: i64, season: i64, day: i64, source: i64| {
            run(&format!("INSERT INTO airing (title, season, number, day, finale, name, source, listed) VALUES ({title}, {season}, 1, {day}, 0, '', {source}, 0)")).await;
        };
        let known = async |title: i64, number: i64| {
            run(&format!("INSERT INTO season (title, number, episodes, name, poster, overview, checked) VALUES ({title}, {number}, 22, '', '', '', 0)")).await;
        };
        show(1, 1989, "ended").await;
        show(2, 2027, "upcoming").await;
        known(1, 11).await;
        airs(2, 1, 1000, source::TRAKT).await;
        airs(1, 12, 1003, source::SIMKL).await;
        assert_eq!(find(&db).await.unwrap(), Seasons::from([(1, 12)]));

        // Each thing that makes it a season of its own.
        for (change, back) in [
            ("UPDATE title SET status = 'returning' WHERE id = 1", "UPDATE title SET status = 'cancelled' WHERE id = 1"),
            ("UPDATE airing SET source = 3 WHERE title = 1", "UPDATE airing SET source = 2 WHERE title = 1"),
            ("UPDATE airing SET day = 1008 WHERE title = 1", "UPDATE airing SET day = 993 WHERE title = 1"),
            ("UPDATE title SET country = 'gb' WHERE id = 2", "UPDATE title SET country = 'us' WHERE id = 2"),
            ("UPDATE title SET year = 1970 WHERE id = 2", "UPDATE title SET year = 2027 WHERE id = 2"),
            ("UPDATE season SET number = 12 WHERE title = 1", "UPDATE season SET number = 11 WHERE title = 1"),
            ("UPDATE season SET episodes = 0 WHERE title = 1", "UPDATE season SET episodes = 22 WHERE title = 1"),
        ] {
            run(change).await;
            assert!(find(&db).await.unwrap().is_empty(), "{change}");
            run(back).await;
            assert_eq!(find(&db).await.unwrap().len(), 1, "{back}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
