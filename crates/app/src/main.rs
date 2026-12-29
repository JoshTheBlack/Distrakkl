mod admin;
mod api;
mod arrivals;
mod auth;
mod backup;
mod calendar;
mod config;
mod crypto;
mod distrakt;
mod doubles;
mod drawing;
mod error;
mod facts;
mod feeds;
mod history;
mod hooks;
mod ids;
mod images;
mod import;
mod invite;
mod jobs;
mod letters;
mod libraries;
mod limits;
mod links;
mod listing;
mod lookup;
mod mail;
mod mail_page;
mod messages;
mod names;
mod net;
mod passkey;
mod people;
mod pictures;
mod ranker;
mod ratings;
mod settings;
mod shares;
mod shelves;
mod sources;
mod storage;
mod titles;
mod version;
mod watchlist;
mod web;

use axum::serve::ListenerExt;
use axum::{
    extract::{Request, State},
    http::{HeaderValue, header},
    middleware::Next,
    response::Response,
};
use config::Config;
use crypto::Vault;
use distrakkl_store::Db;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex as SyncMutex, RwLock, atomic::AtomicI64},
    time::Duration,
};
use tokio::sync::Mutex;

/// The shape of the database. Goes up by one with each release that changes it.
const SCHEMA: &str = "1";

/// Everything the app holds while it runs.
pub struct App {
    pub cfg: Config,
    pub vault: Vault,
    pub db: Db,
    pub net: net::Net,
    pub files: Box<dyn storage::Files>,
    pub settings: RwLock<settings::Values>,
    /// The provider people sign in with, while there is one.
    pub sign_in: RwLock<Option<Arc<config::Oidc>>>,
    pub challenges: passkey::Challenges,
    pub proxy: images::Proxy,
    pub paces: sources::Paces,
    /// Held while facts about titles are written.
    pub storing: Mutex<()>,
    /// Tells the background work to look again at once.
    pub wake: tokio::sync::Notify,
    /// Held while a login at a service is renewed.
    pub renewing: Mutex<()>,
    /// Simkl wants one request at a time.
    pub simkl_turn: Mutex<()>,
    /// One picture is drawn or read at a time, because each can take a lot of memory.
    pub drawing: Mutex<()>,
    pub cards: drawing::Cards,
    /// How far reading someone's history from a service is, or what came of the last time.
    pub reading: SyncMutex<HashMap<(i64, links::Service), history::Reading>>,
    /// Held while a history is read, so that it isn't read twice at once.
    pub turns: SyncMutex<history::Turns>,
    provider: Mutex<Option<auth::Provider>>,
    recheck: Mutex<()>,
    /// Until when the sign-in provider is taken to be out of reach.
    provider_away: AtomicI64,
    guessing: Mutex<()>,
    guesses: SyncMutex<limits::Tries>,
    mailed: SyncMutex<limits::Tries>,
    /// How often someone tried out a webhook.
    tested: SyncMutex<limits::Tries>,
    usage: SyncMutex<HashMap<i64, (i64, u32)>>,
    /// What people's Sonarr, Radarr and Seerr have.
    shelves: shelves::Shelves,
    /// The networks offered in the calendar's filter, and when they were counted.
    networks: SyncMutex<(i64, Arc<Vec<String>>)>,
    /// Seasons that are listed under two shows, and when they were looked for.
    doubles: SyncMutex<(i64, Arc<doubles::Seasons>)>,
    /// Their logos, and when they were read.
    logos: SyncMutex<(i64, Arc<HashMap<String, images::Mark>>)>,
    /// Goes up whenever facts about titles are written.
    pub written: AtomicI64,
}

/// Attached to a response whose page needs a browser rule loosened.
#[derive(Clone)]
pub struct OwnColours;

/// Tells browsers what a page may do. Nothing may load from anywhere that isn't listed here.
pub async fn headers(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    // Colours people choose for their tiers are written on the element itself. They are checked to
    // be colours before they are stored.
    let attributes = if r.extensions().get::<OwnColours>().is_some() { "style-src-attr 'unsafe-inline'; " } else { "" };
    // The provider is allowed because signing out ends on its page.
    let provider = app.provider_origin().unwrap_or_default();
    let csp = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; {attributes}font-src 'self'; connect-src 'self'; manifest-src 'self'; img-src 'self' data: https://wsrv.nl https://image.tmdb.org https://simkl.in; frame-src https://www.youtube-nocookie.com; form-action 'self' {provider}; base-uri 'none'; frame-ancestors 'none'"
    );
    let h = r.headers_mut();
    if let Ok(v) = csp.parse() {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("permissions-policy", "camera=(), microphone=(), geolocation=()"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    if app.cfg.https() {
        h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    }
    h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    r
}

/// The previous version ran as root, so after an upgrade its folder usually belongs to root.
fn writable(folder: &str) -> Result<(), String> {
    let probe = PathBuf::from(folder).join(".can-write");
    std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&probe, "")).and_then(|()| std::fs::remove_file(&probe)).map_err(|e| {
        format!(
            "can't write to {folder} ({e}). The image runs as user 65532; the folder has to belong to it: chown -R 65532:65532 <folder>"
        )
    })
}

/// Opens the database, creating it when it's new, and brings the previous version's data over when
/// that is there and hasn't been yet.
async fn open(cfg: &Config) -> Result<Db, String> {
    if cfg.s3.is_none() || cfg.database_url.starts_with("sqlite:") {
        writable(&cfg.data_dir)?;
    }
    let say = |e: distrakkl_store::Error| format!("the database: {e}");
    let db = Db::connect(&cfg.database_url).await.map_err(say)?;
    db.create_schema().await.map_err(say)?;
    let note = |name: &'static str| {
        let db = db.clone();
        async move {
            db.row("SELECT value FROM setting WHERE name = ?", &distrakkl_store::vals![name])
                .await
                .map(|r| r.map(|r| r.text(0).to_string()))
        }
    };
    if let Some(found) = note("schema").await.map_err(say)? {
        return if found == SCHEMA {
            Ok(db)
        } else {
            Err(format!("this database belongs to another version of the app (it is {found}, this one uses {SCHEMA})"))
        };
    }
    let old = PathBuf::from(&cfg.data_dir).join("app.db");
    if old.exists() {
        tracing::info!("found the previous version's database; bringing it over");
        let keys = import::OldKeys::new(cfg.old_keys.iter().map(String::as_str))?;
        let report = import::run(old.clone(), &db, Vault::new(&cfg.app_key), keys).await?;
        for (what, n) in &report.moved {
            tracing::info!("brought over {n} {what}");
        }
        for l in &report.left {
            tracing::warn!("left behind: {l}");
        }
        let moved = distrakkl_store::vals!["moved", ids::now().to_string()].to_vec();
        db.upsert_many("setting", &["name"], &["name", "value"], vec![moved]).await.map_err(say)?;
        import::pictures(&old, files(cfg)?.as_ref(), &db).await;
    }
    db.upsert_many("setting", &["name"], &["name", "value"], vec![distrakkl_store::vals!["schema", SCHEMA].to_vec()]).await.map_err(say)?;
    Ok(db)
}

fn files(cfg: &Config) -> Result<Box<dyn storage::Files>, String> {
    Ok(match &cfg.s3 {
        Some(s) => {
            let s3 = storage::S3 {
                bucket: s.bucket.clone(),
                region: s.region.clone(),
                key: s.key.clone(),
                secret: s.secret.clone(),
                // Set by whoever runs the server, so it may well be on this very machine.
                http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())?,
            };
            // A rehearsal copy usually still points at the real files.
            if cfg.rehearsal { Box::new(storage::Kept(s3)) } else { Box::new(s3) }
        }
        None => Box::new(storage::Folder(PathBuf::from(&cfg.data_dir).join("files"))),
    })
}

async fn run() -> Result<(), String> {
    let cfg = Config::load()?;
    let vault = Vault::new(&cfg.app_key).with_previous(&cfg.past_keys);
    let db = open(&cfg).await?;
    let port = cfg.port;
    let app = Arc::new(App {
        files: files(&cfg)?,
        cfg,
        vault,
        db,
        net: net::Net::new(),
        settings: Default::default(),
        challenges: Default::default(),
        proxy: Default::default(),
        paces: Default::default(),
        storing: Default::default(),
        wake: Default::default(),
        renewing: Default::default(),
        simkl_turn: Default::default(),
        drawing: Default::default(),
        cards: Default::default(),
        sign_in: Default::default(),
        reading: Default::default(),
        turns: Default::default(),
        provider: Default::default(),
        recheck: Default::default(),
        provider_away: Default::default(),
        guessing: Default::default(),
        guesses: Default::default(),
        mailed: Default::default(),
        tested: Default::default(),
        shelves: Default::default(),
        usage: Default::default(),
        networks: Default::default(),
        doubles: Default::default(),
        logos: Default::default(),
        written: AtomicI64::new(ids::now()),
    });
    let say = |f: error::Fail| format!("{} ({})", f.message, f.detail);
    if app.vault.has_previous() {
        let n = app.renew_secrets().await.map_err(say)?;
        tracing::info!("{n} saved secrets moved to the new APP_KEY; APP_KEY_PREVIOUS can be removed");
    }
    app.load_settings().await.map_err(say)?;
    app.first_run().await.map_err(say)?;
    if app.cfg.rehearsal {
        tracing::warn!("REHEARSAL: nothing leaves this copy, and administrators can look at the app as anyone");
    }
    tokio::spawn(app.clone().run_jobs());
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await.map_err(|e| format!("port {port}: {e}"))?;
    tracing::info!(port, "ready at {}", app.cfg.origin());
    // Send the last part of a page at once: held back to be joined with more, it waits for the
    // browser's receipt, which can take 40 ms.
    let listener = listener.tap_io(|connection| drop(connection.set_nodelay(true)));
    axum::serve(listener, web::router(app)).with_graceful_shutdown(stop()).await.map_err(|e| e.to_string())
}

async fn stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("signals are available");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// The image has no shell or curl, so the program checks itself for Docker's health check.
async fn health() -> bool {
    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".into());
    let r = reqwest::Client::new().get(format!("http://127.0.0.1:{port}/health")).timeout(Duration::from_secs(3)).send().await;
    r.is_ok_and(|r| r.status().is_success())
}

/// Prints a one-time sign-in link, for when nobody can get in any more.
async fn emergency(handle: Option<String>) -> Result<(), String> {
    let cfg = Config::load()?;
    let db = Db::connect(&cfg.database_url).await.map_err(|e| e.to_string())?;
    let (secret, link) = auth::ticket_for(&cfg);
    let person = match &handle {
        Some(h) => {
            let r = db
                .row("SELECT id FROM person WHERE handle = ?", &distrakkl_store::vals![h.to_lowercase()])
                .await
                .map_err(|e| e.to_string())?;
            Some(r.ok_or("There is nobody with that user name.")?.int(0))
        }
        None => None,
    };
    db.run(auth::keep_ticket(&secret, &auth::Ticket { person, admin: person.is_none(), name: String::new() }, 1))
        .await
        .map_err(|e| e.to_string())?;
    println!("Open this within a day: {link}");
    Ok(())
}

/// For when the provider entered in the app is gone, and with it every way to sign in.
async fn use_passkeys() -> Result<(), String> {
    let cfg = Config::load()?;
    if cfg.oidc.is_some() {
        return Err("The provider is set with OIDC_ISSUER, so take that out instead.".into());
    }
    let db = Db::connect(&cfg.database_url).await.map_err(|e| e.to_string())?;
    let sql = "DELETE FROM setting WHERE name = ?";
    db.run(distrakkl_store::Stmt::new(sql, distrakkl_store::vals![auth::PROVIDER_ON])).await.map_err(|e| e.to_string())?;
    println!("People sign in with passkeys again once Distrakkl is restarted. For one without a passkey, use sign-in-link <user name>.");
    Ok(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    if command.as_deref() == Some("health") {
        return if health().await { 0 } else { 1 }.into();
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_ansi(false).init();
    let outcome = match command.as_deref() {
        None => run().await,
        Some("sign-in-link") => emergency(args.next()).await,
        Some("use-passkeys") => use_passkeys().await,
        Some(other) => Err(format!("there is no command \"{other}\"; try: health, sign-in-link [user name], use-passkeys")),
    };
    match outcome {
        Ok(()) => 0.into(),
        Err(e) => {
            tracing::error!("stopped: {e}");
            1.into()
        }
    }
}
