//! What every driver must do. A new driver is finished when this passes against it.
//!
//! Runs on SQLite always, and on each address in `TEST_DATABASES` (separated by spaces). Those
//! databases must be empty and disposable.

use distrakkl_store::{Db, Dialect, Error, Stmt, Val, vals};

fn place(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("distrakkl-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    format!("sqlite:{}", dir.join("t.db").display())
}

#[tokio::test(flavor = "multi_thread")]
async fn every_engine_behaves_the_same() {
    let mut urls = vec![place("contract")];
    urls.extend(std::env::var("TEST_DATABASES").unwrap_or_default().split_whitespace().map(String::from));
    for url in urls {
        let kind = url.split(':').next().unwrap().to_string();
        let db = Db::connect(&url).await.unwrap_or_else(|e| panic!("{kind}: {e}"));
        for t in distrakkl_store::schema::TABLES {
            db.run(Stmt::new(format!("DROP TABLE IF EXISTS {}", t.name), [])).await.unwrap();
        }
        db.create_schema().await.unwrap_or_else(|e| panic!("{kind}: {e}"));
        db.create_schema().await.unwrap_or_else(|e| panic!("{kind}, second time: {e}"));
        check(&db, &kind).await;
        println!("{kind}: ok");
    }
}

async fn setting(db: &Db, name: &str) -> Option<String> {
    db.row("SELECT value FROM setting WHERE name = ?", &vals![name]).await.unwrap().map(|r| r.text(0).to_string())
}

fn add(name: &str, value: &str) -> Stmt {
    Stmt::new("INSERT INTO setting (name, value) VALUES (?, ?)", vals![name, value])
}

async fn check(db: &Db, on: &str) {
    // Text survives exactly, however hostile.
    let nasty = "x'); DROP TABLE setting;-- é🎬\\ \"?$1";
    db.run(add("nasty", nasty)).await.unwrap();
    assert_eq!(setting(db, "nasty").await.as_deref(), Some(nasty), "{on}: text");

    // Keys differ by case.
    db.batch(&[add("Silo", "upper"), add("silo", "lower")]).await.unwrap();
    assert_eq!(setting(db, "Silo").await.as_deref(), Some("upper"), "{on}: case");

    // A failure undoes everything before it in the batch.
    let e = db.batch(&[add("first", "1"), add("silo", "again")]).await.unwrap_err();
    assert!(matches!(e, Error::Duplicate), "{on}: {e:?}");
    assert_eq!(setting(db, "first").await, None, "{on}: a failed batch must leave nothing behind");

    // So does a change based on something out of date.
    db.run(Stmt::new(
        "INSERT INTO board (id, person, name, version, position, created) VALUES (?, ?, ?, ?, ?, ?)",
        vals![7, 1, "Shows", 1, 0, 0],
    ))
    .await
    .unwrap();
    let bump = |from: i64| Stmt::new("UPDATE board SET version = version + 1 WHERE id = 7 AND version = ?", vals![from]).expect(1);
    db.batch(&[bump(1)]).await.unwrap();
    let e = db.batch(&[add("second", "2"), bump(1)]).await.unwrap_err();
    assert!(matches!(e, Error::Conflict), "{on}: {e:?}");
    assert_eq!(setting(db, "second").await, None, "{on}: a conflict must leave nothing behind");

    // Missing numbers and text are told apart from 0 and "".
    let sql = "INSERT INTO person (id, name, handle, email, admin, disabled, zone, picture, old_password, prefs, created, seen) VALUES (?, ?, ?, ?, 0, 0, '', ?, NULL, '{}', 0, 0)";
    db.run(Stmt::new(sql, vals![1, "A", "a", None::<String>, ""])).await.unwrap();
    let r = db.row("SELECT email, picture FROM person WHERE id = ?", &vals![1]).await.unwrap().unwrap();
    assert_eq!((r.opt_text(0), r.opt_text(1)), (None, Some("")), "{on}: missing text");
    let sql = "INSERT INTO board_item (board, title, season, list, tier, position, added, removed) VALUES (1, 1, 0, ?, ?, 0, 0, NULL)";
    db.run(Stmt::new(sql, vals![None::<i64>, 0])).await.unwrap();
    let r = db.row("SELECT list, tier FROM board_item WHERE board = 1", &[]).await.unwrap().unwrap();
    assert_eq!((r.opt_int(0), r.opt_int(1)), (None, Some(0)), "{on}: missing number");

    // Large numbers are exact.
    let big = 9_007_199_254_740_993;
    db.run(Stmt::new("INSERT INTO hidden (person, title, created) VALUES (1, ?, 0)", vals![big])).await.unwrap();
    assert_eq!(db.count("SELECT title FROM hidden", &[]).await.unwrap(), big, "{on}: large numbers");
    assert_eq!(db.count("SELECT COUNT(*) FROM setting", &[]).await.unwrap(), 3, "{on}: counting");

    // Adding or updating many at once, more than fit in one statement.
    let rows = |note: &str| (0..1200).map(|i| vals![format!("job{i}"), i, 0, 0, note].to_vec()).collect::<Vec<Vec<Val>>>();
    let columns = ["name", "due", "ran", "failed", "note"];
    db.upsert_many("job", &["name"], &columns, rows("old")).await.unwrap();
    db.upsert_many("job", &["name"], &columns, rows("new")).await.unwrap();
    assert_eq!(db.count("SELECT COUNT(*) FROM job WHERE note = ?", &vals!["new"]).await.unwrap(), 1200, "{on}: upsert");
    db.upsert_many("hidden", &["person", "title"], &["person", "title", "created"], vec![vals![1, big, 5].to_vec()]).await.unwrap();
    assert_eq!(db.count("SELECT created FROM hidden", &[]).await.unwrap(), 5, "{on}: upsert on two keys");

    // Many readers and writers at once lose nothing.
    db.run(Stmt::new("UPDATE job SET due = 0 WHERE name = 'job0'", [])).await.unwrap();
    let work: Vec<_> = (0..40)
        .map(|_| {
            let db = db.clone();
            tokio::spawn(async move {
                db.run(Stmt::new("UPDATE job SET due = due + 1 WHERE name = 'job0'", []).expect(1)).await.unwrap();
                db.count("SELECT COUNT(*) FROM job", &[]).await.unwrap()
            })
        })
        .collect();
    for w in work {
        assert_eq!(w.await.unwrap(), 1200, "{on}");
    }
    assert_eq!(db.count("SELECT due FROM job WHERE name = 'job0'", &[]).await.unwrap(), 40, "{on}: concurrent changes");

    // Nor do writes that take the same rows in opposite orders.
    db.run(Stmt::new("UPDATE job SET due = 0", [])).await.unwrap();
    let work: Vec<_> = (0..12)
        .map(|i| {
            let db = db.clone();
            tokio::spawn(async move {
                let up = |n: i64| Stmt::new("UPDATE job SET due = due + 1 WHERE name = ?", vals![format!("job{n}")]).expect(1);
                db.batch(&if i % 2 == 0 { [up(1), up(2)] } else { [up(2), up(1)] }).await.unwrap();
            })
        })
        .collect();
    for w in work {
        w.await.unwrap();
    }
    assert_eq!(db.count("SELECT COUNT(*) FROM job WHERE due = 12", &[]).await.unwrap(), 2, "{on}: writes that clash");
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_nobody_waits_for_dont_get_in_the_way() {
    let db = Db::connect(&place("abandoned")).await.unwrap();
    let slow = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300000) SELECT COUNT(*) FROM n";
    for _ in 0..40 {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(2), db.count(slow, &[])).await;
        assert_eq!(db.count("SELECT 1", &[]).await.unwrap(), 1);
    }
}

#[test]
fn unknown_addresses_are_refused_without_repeating_them() {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let e = rt.block_on(Db::connect("oracle://user:hunter2@host/db")).err().unwrap();
    assert!(!e.to_string().contains("hunter2"));
}

#[test]
fn updating_nothing_is_still_valid_sql() {
    assert!(Dialect::Postgres.upsert("t", &["a"], &["a"], 1).ends_with("DO NOTHING"));
    assert!(Dialect::Mysql.upsert("t", &["a"], &["a"], 1).ends_with("UPDATE a = a"));
}
