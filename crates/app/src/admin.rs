//! What administrators see of how the app is doing.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    libraries::Kind as Library,
    links::Service,
};
use distrakkl_store::{Row, vals};
use serde::Serialize;
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// What came of trying one thing out.
#[derive(Serialize, ToSchema)]
pub struct Tried {
    pub what: &'static str,
    pub works: bool,
    pub said: String,
}

/// What came along from the previous version.
#[derive(Serialize, ToSchema)]
pub struct Upgrade {
    pub at: i64,
    pub moved: BTreeMap<String, usize>,
    /// What was left behind, each with the reason.
    pub left: Vec<String>,
}

/// What each table holds, in the words people know. The rest are details of these.
const MOVED: [(&str, &str); 16] = [
    ("person", "People"),
    ("passkey", "Passkeys"),
    ("identity", "Accounts at the sign-in provider"),
    ("link", "Linked Trakt and Simkl accounts"),
    ("title", "Titles"),
    ("airing", "Dates"),
    ("hidden", "Hidden titles"),
    ("view", "Saved calendars"),
    ("share", "Shared pages"),
    ("play", "Episodes and films watched"),
    ("tracked", "Seasons on Distrakt"),
    ("to_watch", "Films to watch"),
    ("backlog", "Titles in a Backlog"),
    ("month_line", "Lines of monthly posts"),
    ("board", "Ranking boards"),
    ("board_item", "Ranked titles"),
];

/// Something an administrator should look at, and where.
#[derive(Serialize, ToSchema)]
pub struct Attention {
    pub text: String,
    pub to: &'static str,
}

/// Something someone did.
#[derive(Serialize, ToSchema)]
pub struct Entry {
    pub at: i64,
    pub who: String,
    pub what: String,
}

#[derive(Serialize, ToSchema)]
pub struct Job {
    pub name: String,
    pub due: i64,
    pub ran: i64,
    /// How often it failed in a row.
    pub failed: i64,
    pub result: String,
}

/// Someone's account at a service, as far as administrators may know.
#[derive(Serialize, ToSchema)]
pub struct Account {
    pub service: Service,
    /// Their name there.
    pub name: String,
    /// When their history was last read, or 0.
    pub read: i64,
}

impl App {
    /// Tries out what is saved on a settings page. None when there is nothing to try there.
    pub async fn try_settings(&self, u: &User, page: &str) -> Res<Option<Vec<Tried>>> {
        u.needs_admin()?;
        let mut out = vec![];
        let mut add = |what, r: Res<String>| {
            out.push(match r {
                Ok(said) => Tried { what, works: true, said },
                Err(f) => {
                    f.log();
                    Tried { what, works: false, said: f.message }
                }
            });
        };
        match page {
            "email" => add("Email", self.test_mail(u).await),
            "invites" => {
                if let Some(r) = self.test_invites().await {
                    add("Invitations", r);
                }
            }
            "titles" => self.test_sources().await.into_iter().for_each(|(what, r)| add(what, r)),
            "libraries" => {
                let have =
                    |what: &str, all: &[String]| if all.is_empty() { String::new() } else { format!(" {what}: {}.", all.join(", ")) };
                for kind in Library::ALL {
                    if let Some(r) = self.test_shared(kind).await {
                        add(
                            kind.label(),
                            r.map(|c| {
                                format!(
                                    "Version {} answers.{}{}",
                                    c.version,
                                    have("Quality profiles", &c.profiles),
                                    have("Folders", &c.folders)
                                )
                            }),
                        );
                    }
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(out))
    }

    pub async fn upgrade(&self, by: &User) -> Res<Upgrade> {
        by.needs_admin()?;
        let note = self.note("imported").await?.and_then(|n| serde_json::from_str::<serde_json::Value>(&n).ok());
        let v = note.ok_or_else(|| Fail::new(404, "This wasn't upgraded from the previous version."))?;
        let count = |t: &str| v["moved"][t].as_u64().map(|n| n as usize);
        Ok(Upgrade {
            at: self.note("moved").await?.and_then(|m| m.parse().ok()).unwrap_or(0),
            moved: MOVED.iter().filter_map(|(t, label)| Some((label.to_string(), count(t)?))).collect(),
            left: v["left"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect(),
        })
    }

    pub async fn attention(&self, by: &User) -> Res<Vec<Attention>> {
        by.needs_admin()?;
        let mut out = vec![];
        let mut add = |text: &str, to| out.push(Attention { text: text.into(), to });
        let set = |n: &str| self.setting(n).is_some();
        if !set("tmdb_api_key") {
            add("There is no TMDB key yet, so titles have few details and some are missing.", "/admin/settings/titles");
        }
        if !self.cfg.past_keys.is_empty() {
            add("Every saved secret now uses the new APP_KEY, so APP_KEY_PREVIOUS can be removed.", "/admin");
        }
        let old = self.old_passwords().await?;
        match old {
            0 => {}
            1 => add("1 person hasn't switched from their old password yet.", "/admin/people"),
            _ => add(&format!("{old} people haven't switched from their old password yet."), "/admin/people"),
        }
        if let Some(o) = self.oidc()
            && o.admin_group.is_none()
        {
            add("Administrators are chosen here. You can use a group at your sign-in provider instead.", "/admin/settings/signin");
        }
        // Of no use any more once nothing here sends email.
        if let Some(why) = self.note("mail_failed").await?.filter(|w| !w.is_empty() && self.mails_invites()) {
            let to = if self.sends_mail() { "/admin/settings/email" } else { "/admin/settings/invites" };
            add(&format!("The last email couldn't be sent. The reason: {why}"), to);
        }
        for r in self.db.rows("SELECT name, note FROM job WHERE failed > 2", &[]).await? {
            add(&format!("The job \"{}\" keeps failing: {}", r.text(0), r.text(1)), "/admin");
        }
        Ok(out)
    }

    /// How much there is of everything, for a glance.
    pub async fn totals(&self, by: &User) -> Res<[(&'static str, i64); 4]> {
        by.needs_admin()?;
        let count = async |sql: &str| self.db.count(sql, &[]).await;
        Ok([
            ("People", count("SELECT COUNT(*) FROM person").await?),
            ("Titles", count("SELECT COUNT(*) FROM title").await?),
            ("Dates", count("SELECT COUNT(*) FROM airing").await?),
            ("Episodes watched", count("SELECT COUNT(*) FROM play").await?),
        ])
    }

    /// What people and administrators did lately, the latest first.
    pub async fn activity(&self, by: &User) -> Res<Vec<Entry>> {
        by.needs_admin()?;
        let rows = self.db.rows("SELECT at, who, what FROM audit ORDER BY at DESC LIMIT 300", &[]).await?;
        Ok(rows.into_iter().map(|mut r| Entry { at: r.int(0), who: r.take(1), what: r.take(2) }).collect())
    }

    /// The background work, and how it's going.
    pub async fn jobs(&self, by: &User) -> Res<Vec<Job>> {
        by.needs_admin()?;
        let rows = self.db.rows("SELECT name, due, ran, failed, note FROM job ORDER BY name", &[]).await?;
        let job = |mut r: Row| Job { name: r.take(0), due: r.int(1), ran: r.int(2), failed: r.int(3), result: r.take(4) };
        Ok(rows.into_iter().map(job).collect())
    }

    /// The Trakt and Simkl accounts someone has linked.
    pub async fn accounts_of(&self, by: &User, person: i64) -> Res<Vec<Account>> {
        by.needs_admin()?;
        let sql = "SELECT service, name, synced FROM link WHERE person = ? AND service IN ('trakt', 'simkl') ORDER BY service";
        let account = |mut r: Row| Some(Account { service: Service::parse(r.text(0))?, name: r.take(1), read: r.int(2) });
        Ok(self.db.rows(sql, &vals![person]).await?.into_iter().filter_map(account).collect())
    }

    /// How many others would be taken for someone new if people signed in with a provider.
    pub async fn without_identity(&self, by: &User) -> Res<i64> {
        by.needs_admin()?;
        let sql = "SELECT COUNT(*) FROM person p WHERE p.disabled = 0 AND p.id <> ? AND p.old_password IS NULL AND NOT EXISTS (SELECT 1 FROM identity i WHERE i.person = p.id)";
        Ok(self.db.count(sql, &vals![by.id]).await?)
    }
}
