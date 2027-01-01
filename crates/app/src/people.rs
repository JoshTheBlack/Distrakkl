//! People: their accounts, preferences, keys and links, and what administrators can do for them.

use crate::{
    App,
    auth::{Ticket, User},
    crypto::{hash, token},
    error::{Fail, Res},
    ids::{self, now},
};
use distrakkl_rules::{filter::Filter, post::Layout, text};
use distrakkl_store::{Stmt, vals};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use utoipa::ToSchema;

/// Everything someone can set for themselves that nothing else needs to search by.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Their usual calendar filter, as it would be written in a page's address.
    pub filter: BTreeMap<String, String>,
    /// The one for films. None means the same one.
    pub films: Option<BTreeMap<String, String>>,
    /// Their usual filters are kept, but not used for now.
    pub paused: bool,
    /// What the filters were before the latest changes, the last one last.
    pub past: Vec<Past>,
    /// Posters only, instead of a poster with the facts beside it.
    pub posters: bool,
    /// The calendar they see first, by its name in an address. Empty for all premieres.
    pub start: String,
    /// The Discord emoji for each network, and the one for networks not listed.
    pub emoji: BTreeMap<String, String>,
    pub default_emoji: String,
    /// Discord allows subscribers twice the length.
    pub nitro: bool,
    /// How their posts are written. None means the way the app writes them.
    pub layout: Option<Layout>,
    /// The shared page written under their posts, as in its address.
    pub link: String,
    /// The introductions they've finished: calendar, distrakt, ranker.
    pub seen: BTreeSet<String>,
    /// Emails they've asked for.
    pub mail: BTreeSet<String>,
    /// The version whose news they've read.
    pub news: String,
}

/// A filter as it was: the one for films, or the other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Past {
    films: bool,
    was: Option<BTreeMap<String, String>>,
}

/// How many steps back a filter can go.
const STEPS: usize = 20;

impl Prefs {
    /// Changes a filter and keeps what it was. `None` lets films follow the other one.
    pub fn refilter(mut self, films: bool, f: Option<&Filter>) -> Self {
        let was = if films { self.films.clone() } else { Some(self.filter.clone()) };
        self = if films { self.with_films(f) } else { self.with_filter(f.unwrap_or(&Filter::default())) };
        if was != if films { self.films.clone() } else { Some(self.filter.clone()) } {
            self.past.push(Past { films, was });
            if self.past.iter().filter(|p| p.films == films).count() > STEPS
                && let Some(i) = self.past.iter().position(|p| p.films == films)
            {
                self.past.remove(i);
            }
        }
        self
    }

    pub fn can_go_back(&self, films: bool) -> bool {
        self.past.iter().any(|p| p.films == films)
    }

    /// The filter as it was before the last change. False when nothing is remembered.
    pub fn go_back(&mut self, films: bool) -> bool {
        let Some(i) = self.past.iter().rposition(|p| p.films == films) else { return false };
        let was = self.past.remove(i).was;
        if films {
            self.films = was
        } else {
            self.filter = was.unwrap_or_default()
        }
        true
    }

    /// What a new person starts with.
    pub fn fresh() -> Self {
        Self { default_emoji: ":tv:".into(), news: env!("CARGO_PKG_VERSION").into(), ..Self::default() }.with_filter(&Filter::starting())
    }

    /// What their calendar of shows, or of films, usually leaves out.
    pub fn usual(&self, films: bool) -> Filter {
        if self.paused { Filter::default() } else { self.kept(films) }
    }

    /// The same, also when it isn't in use.
    pub fn kept(&self, films: bool) -> Filter {
        read_filter(self.films.as_ref().filter(|_| films).unwrap_or(&self.filter))
    }

    pub fn with_filter(mut self, f: &Filter) -> Self {
        self.filter = f.pairs().into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        self
    }

    pub fn with_films(mut self, f: Option<&Filter>) -> Self {
        self.films = f.map(|f| f.pairs().into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        self
    }

    /// Changes the emoji for some networks. An empty one goes back to the usual.
    pub fn set_emoji<'a>(&mut self, usual: Option<&str>, some: impl Iterator<Item = (&'a str, &'a str)>) {
        let tidy = |s: &str| s.chars().filter(|c| !c.is_control() && !c.is_whitespace()).take(80).collect::<String>();
        if let Some(e) = usual {
            self.default_emoji = tidy(e);
        }
        for (network, e) in some.take(500) {
            match tidy(e) {
                e if e.is_empty() => self.emoji.remove(network),
                e => self.emoji.insert(network.chars().take(200).collect(), e),
            };
        }
    }

    pub fn emoji_for(&self, network: &str) -> String {
        let usual = if self.default_emoji.is_empty() { ":tv:" } else { &self.default_emoji };
        self.emoji.get(network).filter(|e| !e.is_empty()).map_or(usual, |e| e).to_string()
    }
}

pub fn read_filter(f: &BTreeMap<String, String>) -> Filter {
    Filter::parse(f.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

#[derive(Serialize, ToSchema)]
pub struct Person {
    pub id: i64,
    pub name: String,
    /// Their user name: the one from before the move, or made from what the sign-in provider calls them.
    pub handle: String,
    pub email: Option<String>,
    pub admin: bool,
    /// Switched off: can't sign in, but nothing of theirs is deleted.
    pub disabled: bool,
    pub joined: i64,
    pub last_seen: i64,
    /// Whether they still have to switch from their old password.
    pub not_switched: bool,
    /// Whether they have any way to sign in at all.
    pub can_sign_in: bool,
    pub picture: Option<String>,
    /// Their name at Discord, if the sign-in provider passes it on.
    pub discord: Option<String>,
}

/// An account at the sign-in provider that belongs to someone here.
#[derive(Serialize, ToSchema)]
pub struct Identity {
    pub id: String,
    pub issuer: String,
    /// The provider's own ID for them.
    pub subject: String,
    pub linked: i64,
    /// Whether it is at the provider that is set up now.
    pub current: bool,
}

const LIST: &str = "SELECT p.id, p.name, p.handle, p.email, p.admin, p.disabled, p.created, p.seen, p.old_password,
    (SELECT COUNT(*) FROM identity i WHERE i.person = p.id), (SELECT COUNT(*) FROM passkey k WHERE k.person = p.id), p.picture,
    (SELECT l.name FROM link l WHERE l.person = p.id AND l.service = 'discord') FROM person p";

#[derive(Serialize, ToSchema)]
pub struct Key {
    pub id: i64,
    pub name: String,
    pub writes: bool,
    pub created: i64,
    /// 0 when it never does.
    pub expires: i64,
    pub last_used: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Passkey {
    pub id: String,
    pub name: String,
    pub created: i64,
    pub last_used: i64,
}

pub fn tidy(s: &str, most: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(most).collect()
}

pub fn email(s: &str) -> Res<Option<String>> {
    let e = s.trim().to_lowercase();
    if e.is_empty() {
        return Ok(None);
    }
    let good = e.len() < 190 && !e.contains(|c: char| c.is_whitespace() || c.is_control() || "<>,;\"".contains(c));
    match e.split_once('@') {
        Some((a, b)) if good && !a.is_empty() && b.contains('.') && !b.contains('@') => Ok(Some(e)),
        _ => Err(Fail::bad("That doesn't look like an email address.")),
    }
}

/// Every table that says whose a row is. They go when the person does.
const THEIRS: &[&str] = &[
    "identity",
    "passkey",
    "session",
    "api_key",
    "ticket",
    "feed",
    "link",
    "listed",
    "hidden",
    "view",
    "tally",
    "known",
    "hook",
    "hook_way",
    "hook_send",
    "share",
    "featured",
    "letter",
    "play",
    "tracked",
    "to_watch",
    "backlog",
    "month_line",
    "board",
];

/// Of those, the ones that are about getting in. They stay when only someone's data goes.
const ACCESS: &[&str] = &["identity", "passkey", "session", "api_key", "ticket"];

/// A one-time link nobody has used yet.
#[derive(Serialize, ToSchema)]
pub struct Open {
    /// Not the link itself, which isn't kept.
    pub id: String,
    /// Whose account it opens, or the name of someone new.
    pub name: String,
    pub expires: i64,
}

impl App {
    /// The log is a convenience, so failing to write it never fails what was being logged.
    pub async fn record(&self, who: &str, what: &str) {
        let write = [
            Stmt::new("DELETE FROM audit WHERE at < ?", vals![now() - 180 * 86_400]),
            Stmt::new("INSERT INTO audit (id, at, who, what) VALUES (?, ?, ?, ?)", vals![ids::next(), now(), who, what]),
        ];
        if let Err(e) = self.db.batch(&write).await {
            tracing::warn!("the activity log couldn't be written: {e}");
        }
    }

    pub async fn people(&self, by: &User) -> Res<Vec<Person>> {
        by.needs_admin()?;
        let rows = self.db.rows(&format!("{LIST} ORDER BY p.name"), &[]).await?;
        let mut all: Vec<Person> = rows
            .iter()
            .map(|r| Person {
                id: r.int(0),
                name: r.text(1).into(),
                handle: r.text(2).into(),
                email: r.opt_text(3).map(String::from),
                admin: r.flag(4),
                disabled: r.flag(5),
                joined: r.int(6),
                last_seen: r.int(7),
                not_switched: r.opt_text(8).is_some(),
                // An old way in only counts in the kind of installation it belongs to.
                can_sign_in: r.opt_text(8).is_some() || r.int(if self.oidc().is_some() { 9 } else { 10 }) > 0,
                picture: r.opt_text(11).map(String::from),
                discord: r.opt_text(12).map(String::from),
            })
            .collect();
        all.sort_by_cached_key(|p| text::sort_key(&p.name));
        Ok(all)
    }

    pub async fn person_name(&self, id: i64) -> Res<String> {
        let r = self.db.row("SELECT name FROM person WHERE id = ?", &vals![id]).await?;
        r.map(|r| r.text(0).to_string()).ok_or_else(|| Fail::missing("person"))
    }

    /// Makes changes, unless they would leave nobody in charge.
    async fn keep_someone(&self, changes: &[Stmt]) -> Res<()> {
        let mut steps = changes.to_vec();
        // Writes a row only while an administrator remains, and undoes everything when it can't.
        steps.push(
            Stmt::new(
                "INSERT INTO ticket (hash, kind, person, data, expires) SELECT 'in-charge', 'check', NULL, '', 0 FROM person WHERE admin = 1 AND disabled = 0 LIMIT 1",
                vals![],
            )
            .expect(1),
        );
        steps.push(Stmt::new("DELETE FROM ticket WHERE hash = 'in-charge'", vals![]));
        self.db.batch(&steps).await.map(drop).map_err(|e| match e {
            distrakkl_store::Error::Conflict => Fail::bad("There has to be at least one administrator who can sign in."),
            e => e.into(),
        })
    }

    pub async fn set_admin(&self, by: &User, id: i64, on: bool) -> Res<()> {
        by.needs_admin()?;
        if self.oidc().is_some_and(|o| o.admin_group.is_some()) {
            return Err(Fail::bad("Administrators are the members of a group at the sign-in provider. Change it there."));
        }
        let name = self.person_name(id).await?;
        let change = Stmt::new("UPDATE person SET admin = ? WHERE id = ?", vals![on, id]);
        self.keep_someone(&[change]).await?;
        self.record(&by.name, &format!("{} {name} an administrator", if on { "Made" } else { "Stopped" })).await;
        Ok(())
    }

    pub async fn set_disabled(&self, by: &User, id: i64, off: bool) -> Res<()> {
        by.needs_admin()?;
        let name = self.person_name(id).await?;
        let mut steps = vec![Stmt::new("UPDATE person SET disabled = ? WHERE id = ?", vals![off, id])];
        if off {
            steps.push(Stmt::new("DELETE FROM session WHERE person = ?", vals![id]));
        }
        self.keep_someone(&steps).await?;
        self.record(&by.name, &format!("Switched {} {name}'s account", if off { "off" } else { "on" })).await;
        Ok(())
    }

    /// Deletes someone and everything that is theirs. Facts about titles stay, since they aren't.
    pub async fn delete_person(&self, by: &User, id: i64) -> Res<()> {
        if by.id != id {
            by.needs_admin()?;
        }
        let name = self.person_name(id).await?;
        let picture =
            self.db.row("SELECT picture FROM person WHERE id = ?", &vals![id]).await?.and_then(|r| r.opt_text(0).map(String::from));
        let mut steps = Self::without(id, |_| true);
        steps.push(Stmt::new("DELETE FROM person WHERE id = ?", vals![id]));
        self.keep_someone(&steps).await?;
        if let Some(p) = picture {
            let _ = self.files.delete(&p).await;
        }
        self.record(
            &by.name,
            &if by.id == id { "Deleted their own account".into() } else { format!("Deleted {name} and everything of theirs") },
        )
        .await;
        Ok(())
    }

    /// The statements that delete someone's rows from the tables chosen.
    fn without(id: i64, which: impl Fn(&str) -> bool) -> Vec<Stmt> {
        let boards = "SELECT id FROM board WHERE person = ?";
        let mut steps = vec![
            crate::shares::retire_all(id),
            Stmt::new(format!("DELETE FROM tier WHERE list IN (SELECT id FROM board_list WHERE board IN ({boards}))"), vals![id]),
            Stmt::new(format!("DELETE FROM board_list WHERE board IN ({boards})"), vals![id]),
            Stmt::new(format!("DELETE FROM board_item WHERE board IN ({boards})"), vals![id]),
        ];
        steps.extend(THEIRS.iter().filter(|t| which(t)).map(|t| Stmt::new(format!("DELETE FROM {t} WHERE person = ?"), vals![id])));
        steps
    }

    /// Empties someone's account: everything they made or read in goes, and they can still sign in.
    pub async fn empty_person(&self, by: &User, id: i64) -> Res<()> {
        by.needs_admin()?;
        let name = self.person_name(id).await?;
        self.db.batch(&Self::without(id, |t| !ACCESS.contains(&t))).await?;
        self.record(&by.name, &format!("Emptied {name}'s account")).await;
        Ok(())
    }

    /// Signs someone out everywhere, such as when a device of theirs was lost.
    pub async fn sign_out(&self, by: &User, id: i64) -> Res<()> {
        by.needs_admin()?;
        let name = self.person_name(id).await?;
        self.db.run(Stmt::new("DELETE FROM session WHERE person = ?", vals![id])).await?;
        self.record(&by.name, &format!("Signed {name} out everywhere")).await;
        Ok(())
    }

    pub async fn identities(&self, by: &User, id: i64) -> Res<Vec<Identity>> {
        by.needs_admin()?;
        self.person_name(id).await?;
        let sql = "SELECT issuer, subject, created FROM identity WHERE person = ? ORDER BY created";
        let now = self.oidc_entered().map(|o| o.issuer.trim_end_matches('/').to_string());
        let one = |r: &distrakkl_store::Row| {
            let (issuer, subject) = (r.text(0).to_string(), r.text(1).to_string());
            let current = now.as_deref() == Some(issuer.trim_end_matches('/'));
            Identity { id: hash(&format!("{issuer}#{subject}")), issuer, subject, linked: r.int(2), current }
        };
        Ok(self.db.rows(sql, &vals![id]).await?.iter().map(one).collect())
    }

    /// Connects an account at the provider to someone by hand. An old password stays until they sign
    /// in that way, in case the wrong account was connected.
    pub async fn link_identity(&self, by: &User, id: i64, subject: &str) -> Res<Identity> {
        by.needs_admin()?;
        let name = self.person_name(id).await?;
        let subject = subject.trim();
        if subject.is_empty() || subject.len() > 191 || !subject.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Fail::bad(
                "Enter the ID the provider has for them, which it sends as \"sub\". It has no spaces and at most 191 characters.",
            ));
        }
        // As the provider writes it itself, because that is what a sign-in is compared with.
        let issuer = self.issuer().await?;
        let taken = "SELECT p.id, p.name FROM identity i JOIN person p ON p.id = i.person WHERE i.issuer = ? AND i.subject = ?";
        if let Some(r) = self.db.row(taken, &vals![&issuer, subject]).await? {
            return Err(Fail::bad(if r.int(0) == id {
                format!("{name} already has that account.")
            } else {
                format!("That account already belongs to {} here. Disconnect it there first.", r.text(1))
            }));
        }
        let at = now();
        self.db
            .run(Stmt::new("INSERT INTO identity (issuer, subject, person, created) VALUES (?, ?, ?, ?)", vals![&issuer, subject, id, at]))
            .await?;
        self.record(&by.name, &format!("Connected an account at the sign-in provider to {name}")).await;
        Ok(Identity { id: hash(&format!("{issuer}#{subject}")), issuer, subject: subject.into(), linked: at, current: true })
    }

    /// Disconnects one, and signs the person out, since they may have come in with it.
    pub async fn unlink_identity(&self, by: &User, id: i64, identity: &str) -> Res<()> {
        let all = self.identities(by, id).await?;
        let gone = all.iter().find(|i| i.id == identity).ok_or_else(|| Fail::missing("account"))?;
        if by.id == id && gone.current && all.iter().filter(|i| i.current).count() == 1 && self.oidc().is_some() {
            return Err(Fail::bad("That would lock you out yourself."));
        }
        let name = self.person_name(id).await?;
        let mut steps =
            vec![Stmt::new("DELETE FROM identity WHERE issuer = ? AND subject = ? AND person = ?", vals![&gone.issuer, &gone.subject, id])];
        if by.id != id {
            steps.push(Stmt::new("DELETE FROM session WHERE person = ?", vals![id]));
        }
        self.db.batch(&steps).await?;
        self.record(&by.name, &format!("Disconnected an account at the sign-in provider from {name}")).await;
        Ok(())
    }

    /// Takes away every way someone has of getting in, keys for programs included. What is theirs
    /// stays, and a one-time link lets them in again.
    pub async fn forget_sign_in(&self, by: &User, id: i64) -> Res<()> {
        by.needs_admin()?;
        if by.id == id {
            return Err(Fail::bad("That would lock you out yourself."));
        }
        let name = self.person_name(id).await?;
        let mut steps: Vec<_> = ACCESS.iter().map(|t| Stmt::new(format!("DELETE FROM {t} WHERE person = ?"), vals![id])).collect();
        steps.push(Stmt::new("UPDATE person SET old_password = NULL WHERE id = ?", vals![id]));
        self.db.batch(&steps).await?;
        self.record(&by.name, &format!("Removed every way {name} could sign in")).await;
        Ok(())
    }

    /// One-time links that still work.
    pub async fn open_links(&self, by: &User) -> Res<Vec<Open>> {
        by.needs_admin()?;
        let sql = "SELECT t.hash, p.name, t.data, t.expires FROM ticket t LEFT JOIN person p ON p.id = t.person WHERE t.kind = 'join' AND t.expires > ? ORDER BY t.expires";
        let rows = self.db.rows(sql, &vals![now()]).await?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let named = || serde_json::from_str::<Ticket>(r.text(2)).map(|t| t.name).unwrap_or_default();
                Open { name: r.opt_text(1).map_or_else(named, String::from), expires: r.int(3), id: r.take(0) }
            })
            .collect())
    }

    pub async fn cancel_link(&self, by: &User, id: &str) -> Res<()> {
        by.needs_admin()?;
        if self.db.run(Stmt::new("DELETE FROM ticket WHERE hash = ? AND kind = 'join'", vals![id])).await? == 0 {
            return Err(Fail::missing("link"));
        }
        self.record(&by.name, "Cancelled a one-time link").await;
        Ok(())
    }

    pub async fn set_email(&self, by: &User, id: i64, address: &str) -> Res<()> {
        by.needs_admin()?;
        let e = email(address)?;
        self.db.run(Stmt::new("UPDATE person SET email = ? WHERE id = ?", vals![e, id])).await?;
        Ok(())
    }

    /// A one-time link that lets a known person connect a new way of signing in, or a new person join.
    pub async fn sign_in_link(&self, by: &User, person: Option<i64>, name: &str) -> Res<String> {
        by.needs_admin()?;
        let who = match person {
            Some(id) => self.person_name(id).await?,
            None if self.oidc().is_some() => return Err(Fail::bad("New people sign in through the provider, so invite them there.")),
            None => tidy(name, 100),
        };
        let link =
            self.make_ticket(&Ticket { person, admin: false, name: if person.is_none() { who.clone() } else { String::new() } }, 7).await?;
        self.record(&by.name, &format!("Made a one-time link for {}", if who.is_empty() { "a new person" } else { &who })).await;
        Ok(link)
    }

    // ---- Your own account ----

    pub async fn save_prefs(&self, u: &User, p: &Prefs) -> Res<()> {
        let data = serde_json::to_string(p).map_err(|e| Fail::bad("Those preferences couldn't be saved.").detail(e))?;
        if data.len() > 200_000 {
            return Err(Fail::bad("That's too much to save."));
        }
        self.db.run(Stmt::new("UPDATE person SET prefs = ? WHERE id = ?", vals![data, u.id])).await?;
        Ok(())
    }

    pub async fn save_profile(&self, u: &User, name: &str, zone: &str) -> Res<()> {
        let name = tidy(name, 100);
        if name.is_empty() {
            return Err(Fail::bad("Enter a name."));
        }
        if jiff::tz::TimeZone::get(zone).is_err() {
            return Err(Fail::bad("That isn't a time zone the app knows. Pick one from the list, such as Europe/London."));
        }
        self.db.run(Stmt::new("UPDATE person SET name = ?, zone = ? WHERE id = ?", vals![name, zone, u.id])).await?;
        Ok(())
    }

    pub async fn keys(&self, u: &User) -> Res<Vec<Key>> {
        let rows =
            self.db.rows("SELECT id, name, writes, created, expires, used FROM api_key WHERE person = ? ORDER BY id", &vals![u.id]).await?;
        Ok(rows
            .iter()
            .map(|r| Key {
                id: r.int(0),
                name: r.text(1).into(),
                writes: r.flag(2),
                created: r.int(3),
                expires: r.int(4),
                last_used: r.int(5),
            })
            .collect())
    }

    /// Returns the key itself, which can't be shown again.
    pub async fn make_key(&self, u: &User, name: &str, writes: bool, days: i64) -> Res<String> {
        let name = tidy(name, 60);
        if name.is_empty() {
            return Err(Fail::bad("Give the key a name, so you'll know later what uses it."));
        }
        if !(0..=3650).contains(&days) {
            return Err(Fail::bad("A key can last up to ten years, or for good."));
        }
        if self.keys(u).await?.len() >= 25 {
            return Err(Fail::bad("You have 25 keys. Remove one you no longer use first."));
        }
        let key = format!("dk_{}", token());
        let expires = if days == 0 { 0 } else { now() + days * 86_400 };
        self.db
            .run(Stmt::new(
                "INSERT INTO api_key (id, hash, person, name, writes, created, expires, used) VALUES (?, ?, ?, ?, ?, ?, ?, 0)",
                vals![ids::next(), hash(&key), u.id, &name, writes, now(), expires],
            ))
            .await?;
        self.record(&u.name, &format!("Made the API key \"{name}\"")).await;
        Ok(key)
    }

    pub async fn remove_key(&self, u: &User, id: i64) -> Res<()> {
        let n = self.db.run(Stmt::new("DELETE FROM api_key WHERE id = ? AND person = ?", vals![id, u.id])).await?;
        if n == 0 { Err(Fail::missing("key")) } else { Ok(()) }
    }

    pub async fn passkeys(&self, u: &User) -> Res<Vec<Passkey>> {
        let rows = self.db.rows("SELECT id, name, created, used FROM passkey WHERE person = ? ORDER BY created", &vals![u.id]).await?;
        Ok(rows.iter().map(|r| Passkey { id: r.text(0).into(), name: r.text(1).into(), created: r.int(2), last_used: r.int(3) }).collect())
    }

    pub async fn remove_passkey(&self, u: &User, id: &str) -> Res<()> {
        // The condition is part of the statement, so two tabs can't remove the last two between them.
        let sql = "DELETE FROM passkey WHERE id = ? AND person = ? AND (SELECT n FROM (SELECT COUNT(*) AS n FROM passkey WHERE person = ?) AS c) > 1";
        if self.db.run(Stmt::new(sql, vals![id, u.id, u.id])).await? == 0 {
            return Err(Fail::bad("That's your only passkey. Add another before removing it, or you couldn't sign in again."));
        }
        self.record(&u.name, "Removed a passkey").await;
        Ok(())
    }

    pub async fn rename_passkey(&self, u: &User, id: &str, name: &str) -> Res<()> {
        let name = tidy(name, 60);
        if name.is_empty() {
            return Err(Fail::bad("Enter a name."));
        }
        // MySQL counts only rows that really changed, so whether it exists is asked separately.
        if self.db.count("SELECT COUNT(*) FROM passkey WHERE id = ? AND person = ?", &vals![id, u.id]).await? == 0 {
            return Err(Fail::missing("passkey"));
        }
        self.db.run(Stmt::new("UPDATE passkey SET name = ? WHERE id = ? AND person = ?", vals![name, id, u.id])).await?;
        Ok(())
    }

    /// Ends every session but the one in use.
    pub async fn sign_out_elsewhere(&self, u: &User) -> Res<u64> {
        Ok(self.db.run(Stmt::new("DELETE FROM session WHERE person = ? AND csrf <> ?", vals![u.id, &u.csrf])).await?)
    }

    pub async fn finish_intro(&self, u: &User, which: &str) -> Res<()> {
        let mut p = u.prefs.clone();
        if ["calendar", "distrakt", "ranker"].contains(&which) && p.seen.insert(which.into()) {
            self.save_prefs(u, &p).await?;
        }
        Ok(())
    }

    /// Look at the app as someone else. Exists only on a rehearsal copy.
    pub async fn view_as(&self, by: &User, session: &str, person: Option<i64>) -> Res<()> {
        if !self.cfg.rehearsal {
            return Err(Fail::missing("page"));
        }
        // While looking as someone else, `by` is that someone; only the session knows better.
        let sql = "UPDATE session SET viewing_as = ? WHERE hash = ? AND person IN (SELECT id FROM person WHERE admin = 1)";
        if self.db.run(Stmt::new(sql, vals![person, hash(session)])).await? == 0 {
            return Err(Fail::new(403, "Only administrators can do this."));
        }
        let who = match person {
            Some(id) => self.person_name(id).await?,
            None => "themselves again".into(),
        };
        self.record(by.seen_by.as_deref().unwrap_or(&by.name), &format!("Looks at the app as {who}")).await;
        Ok(())
    }

    // ---- Pictures ----

    /// Draws a picture again at the right size, as WebP.
    pub async fn draw_picture(&self, body: Vec<u8>) -> Res<Vec<u8>> {
        let _turn = self.drawing.lock().await;
        tokio::task::spawn_blocking(move || crate::pictures::avatar(&body))
            .await
            .map_err(|e| Fail::new(500, "The picture couldn't be read.").detail(e))?
    }

    /// Draws a picture again and keeps it. Returns its name.
    pub async fn store_picture(&self, body: Vec<u8>) -> Res<String> {
        let small = self.draw_picture(body).await?;
        // A new name each time, so that browsers can keep each picture for good.
        let name = format!("{}.webp", token()[..24].replace(['-', '_'], "x"));
        self.files.put(&name, small).await?;
        Ok(name)
    }

    pub async fn set_picture(&self, u: &User, body: Vec<u8>) -> Res<()> {
        let name = self.store_picture(body).await?;
        self.db.run(Stmt::new("UPDATE person SET picture = ? WHERE id = ?", vals![&name, u.id])).await?;
        if let Some(old) = &u.picture {
            let _ = self.files.delete(old).await;
        }
        Ok(())
    }

    pub async fn remove_picture(&self, u: &User) -> Res<()> {
        self.db.run(Stmt::new("UPDATE person SET picture = NULL WHERE id = ?", vals![u.id])).await?;
        if let Some(old) = &u.picture {
            let _ = self.files.delete(old).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_someone_leaves_nothing_of_theirs() {
        let mut owned: Vec<_> =
            distrakkl_store::schema::TABLES.iter().filter(|t| t.columns.iter().any(|c| c.0 == "person")).map(|t| t.name).collect();
        let mut gone = THEIRS.to_vec();
        owned.sort();
        gone.sort();
        assert_eq!(owned, gone);
    }

    #[test]
    fn addresses_that_could_do_harm_are_refused() {
        assert_eq!(email(" A@B.test ").unwrap().as_deref(), Some("a@b.test"));
        assert_eq!(email("").unwrap(), None);
        for bad in ["a", "a@b", "a@b.test\nBcc: c@d.test", "a@b.test,c@d.test", "<a@b.test>", "a@b@c.test"] {
            assert!(email(bad).is_err(), "{bad}");
        }
    }
}
