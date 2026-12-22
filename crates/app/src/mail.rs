//! Email. Optional: without a mail server set up, nothing here does anything.
//!
//! Messages are queued and sent in the background, so a mail server that is slow or away never
//! keeps anyone waiting. `Post` is the only thing that knows how a message leaves the building;
//! another way of sending is another implementation of it.

use crate::{
    App,
    auth::{Ticket, User},
    error::{Fail, Res},
    ids::{self, now},
};
use distrakkl_store::{Stmt, vals};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{
        Mailbox,
        header::{ContentType, Header, HeaderName, HeaderValue},
    },
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
};
use std::{future::Future, pin::Pin, time::Duration};

pub struct Mail {
    pub to: String,
    pub subject: String,
    pub body: String,
    /// Where to stop getting ones like it, for those that aren't about the account itself.
    pub stop: Option<String>,
}

pub trait Post: Send + Sync {
    fn send<'a>(&'a self, m: &'a Mail) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

struct Smtp {
    from: Mailbox,
    server: AsyncSmtpTransport<Tokio1Executor>,
}

impl Smtp {
    fn new(host: &str, port: u16, login: Option<(String, String)>, from: &str) -> Result<Self, String> {
        let from = from.parse().map_err(|_| "The sender isn't a complete email address.")?;
        let secure = TlsParameters::new(host.to_string()).map_err(|e| e.to_string())?;
        let tls = match port {
            465 => Tls::Wrapper(secure),
            // Port 25 is for a mail server on your own network, which may have no certificate. A
            // password is only ever sent encrypted.
            25 if login.is_none() => Tls::Opportunistic(secure),
            _ => Tls::Required(secure),
        };
        let mut b =
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).port(port).tls(tls).timeout(Some(Duration::from_secs(20)));
        if let Some((user, password)) = login {
            b = b.credentials(Credentials::new(user, password));
        }
        Ok(Self { from, server: b.build() })
    }
}

/// Lets mail programs show a button of their own for it.
#[derive(Clone)]
struct Unsubscribe(String);

impl Header for Unsubscribe {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str("List-Unsubscribe")
    }
    fn parse(s: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self(s.into()))
    }
    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), self.0.clone())
    }
}

/// Says that button may work without opening a page.
#[derive(Clone)]
struct OneClick;

impl Header for OneClick {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str("List-Unsubscribe-Post")
    }
    fn parse(_: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self)
    }
    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), "List-Unsubscribe=One-Click".into())
    }
}

impl Post for Smtp {
    fn send<'a>(&'a self, m: &'a Mail) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let to: Mailbox = m.to.parse().map_err(|_| "that isn't an email address")?;
            let mut b = Message::builder().from(self.from.clone()).to(to).subject(&m.subject).header(ContentType::TEXT_PLAIN);
            if let Some(stop) = &m.stop {
                b = b.header(Unsubscribe(format!("<{stop}>"))).header(OneClick);
            }
            let message = b.body(m.body.clone());
            self.server.send(message.map_err(|e| e.to_string())?).await.map(drop).map_err(|e| e.to_string())
        })
    }
}

/// How long to wait before each new try, in minutes. After the last, a message is given up on.
const TRIES: [i64; 6] = [1, 5, 30, 120, 480, 1_440];

/// Days before old passwords are deleted on which their owners are reminded.
const REMIND: [i64; 3] = [30, 7, 1];

impl App {
    /// The way mail is sent, or None when it isn't set up. A rehearsal copy never sends any.
    fn post(&self) -> Option<Result<Box<dyn Post>, String>> {
        let host = self.setting("smtp_host").filter(|_| !self.cfg.rehearsal)?;
        let port = self.setting("smtp_port").and_then(|p| p.parse().ok()).unwrap_or(587);
        let login = self.setting("smtp_user").zip(self.setting("smtp_password"));
        let from = self.setting("mail_from").unwrap_or_default();
        Some(Smtp::new(&host, port, login, &from).map(|s| Box::new(s) as Box<dyn Post>))
    }

    pub fn sends_mail(&self) -> bool {
        !self.cfg.rehearsal && self.setting("smtp_host").is_some() && self.setting("mail_from").is_some()
    }

    /// Sends one message straight away and says what came of it.
    pub async fn test_mail(&self, u: &User) -> Res<String> {
        let r = self.db.row("SELECT email FROM person WHERE id = ? AND email <> ''", &vals![u.id]).await?;
        let to = r
            .map(|mut r| r.take(0))
            .ok_or_else(|| Fail::bad("Your account has no email address to send a test to. Add one under People."))?;
        let post = self.post().ok_or_else(|| Fail::bad("Enter a mail server and a sender first."))?.map_err(Fail::bad)?;
        let body = "This is a test from Distrakkl. If you can read it, email works.\n".to_string();
        post.send(&Mail { to: to.clone(), subject: "Distrakkl can send email".into(), body, stop: None })
            .await
            .map_err(|e| Fail::new(502, format!("The mail server said: {e}")))?;
        Ok(format!("Sent a test to {to}."))
    }

    pub async fn queue_mail(&self, m: &Mail) -> Res<()> {
        // Messages can hold a link that signs someone in, so they're kept sealed.
        let body = self.vault.seal("mail", &m.body);
        let sql = "INSERT INTO mail (id, recipient, subject, body, stop, due, tries) VALUES (?, ?, ?, ?, ?, ?, 0)";
        self.db.run(Stmt::new(sql, vals![ids::next(), &m.to, &m.subject, body, m.stop.as_deref().unwrap_or(""), now()])).await?;
        self.run_soon("Email").await
    }

    pub async fn send_queued(&self) -> Res<String> {
        let Some(post) = self.post() else { return Ok("Nothing to do".into()) };
        let post = post.map_err(Fail::bad)?;
        let due = self
            .db
            .rows("SELECT id, recipient, subject, body, tries, stop FROM mail WHERE due <= ? ORDER BY due LIMIT 50", &vals![now()])
            .await?;
        let (mut sent, mut failed) = (0, 0);
        for mut r in due {
            let (id, tries) = (r.int(0), r.int(4));
            let Some(body) = self.vault.open("mail", r.text(3)) else {
                self.db.run(Stmt::new("DELETE FROM mail WHERE id = ?", vals![id])).await?;
                continue;
            };
            let done = post
                .send(&Mail { to: r.take(1), subject: r.take(2), body, stop: Some(r.take(5)).filter(|s: &String| !s.is_empty()) })
                .await;
            let step = match (done, TRIES.get(tries as usize)) {
                (Err(why), Some(wait)) => {
                    failed += 1;
                    tracing::warn!("a message couldn't be sent and will be tried again: {why}");
                    Stmt::new("UPDATE mail SET tries = tries + 1, due = ? WHERE id = ?", vals![now() + wait * 60, id])
                }
                (Err(why), None) => {
                    failed += 1;
                    tracing::error!("a message was given up on after {} tries: {why}", TRIES.len() + 1);
                    Stmt::new("DELETE FROM mail WHERE id = ?", vals![id])
                }
                (Ok(()), _) => {
                    sent += 1;
                    Stmt::new("DELETE FROM mail WHERE id = ?", vals![id])
                }
            };
            self.db.run(step).await?;
        }
        Ok(match (sent, failed) {
            (0, 0) => "Nothing to do".into(),
            _ => format!("Sent {sent} messages; {failed} will be tried again"),
        })
    }

    /// Emails someone a one-time link of their own.
    pub async fn mail_link(&self, by: &User, person: i64) -> Res<String> {
        by.needs_admin()?;
        let r = self.db.row("SELECT name, email FROM person WHERE id = ?", &vals![person]).await?.ok_or_else(|| Fail::missing("person"))?;
        let to = Some(r.text(1).to_string()).filter(|e| !e.is_empty()).ok_or_else(|| Fail::bad("Save an email address for them first."))?;
        if !self.sends_mail() {
            return Err(Fail::bad("Set up email in the settings first."));
        }
        let link = self.sign_in_link(by, Some(person), "").await?;
        let body = format!(
            "Hello {},\n\nThis link signs you in to Distrakkl and lets you set up how you'll sign in from now on. Everything of yours is still there.\n\n{link}\n\nIt works once, for a week. If you weren't expecting it, you can ignore it.\n",
            r.text(0)
        );
        self.queue_mail(&Mail { to: to.clone(), subject: "Your sign-in link for Distrakkl".into(), body, stop: None }).await?;
        Ok(to)
    }

    /// Writes to everyone who still has a password from the previous version. Returns how many.
    pub async fn mail_unswitched(&self, by: &User) -> Res<usize> {
        by.needs_admin()?;
        if !self.sends_mail() {
            return Err(Fail::bad("Set up email in the settings first."));
        }
        let n = self.remind(None).await?;
        self.record(&by.name, &format!("Emailed {n} people about the new way to sign in")).await;
        Ok(n)
    }

    async fn remind(&self, days: Option<i64>) -> Res<usize> {
        let people = self
            .db
            .rows(
                "SELECT id, name, email FROM person WHERE old_password IS NOT NULL AND email IS NOT NULL AND email <> '' AND disabled = 0",
                &[],
            )
            .await?;
        for r in &people {
            let link = self.make_ticket(&Ticket { person: Some(r.int(0)), admin: false, name: String::new() }, 7).await?;
            let when = days.map_or(String::new(), |d| {
                format!(
                    "Your old password stops working in {}. After that you'd need an administrator to let you back in.\n\n",
                    if d == 1 { "a day".into() } else { format!("{d} days") }
                )
            });
            let body = format!(
                "Hello {},\n\nDistrakkl has a new version, and it no longer uses passwords. Your shows, your history and your rankings came along.\n\n{when}Open this link once to choose how you'll sign in:\n\n{link}\n\nIt works for a week. After that, sign in one last time with your old name and password at {}.\n",
                r.text(1),
                self.cfg.link("/login")
            );
            self.queue_mail(&Mail { to: r.text(2).into(), subject: "Distrakkl: set up your new sign-in".into(), body, stop: None }).await?;
        }
        Ok(people.len())
    }

    /// Sends the reminders that are due before old passwords are deleted at `end`.
    pub async fn remind_if_due(&self, end: i64) -> Res<()> {
        if !self.sends_mail() {
            return Ok(());
        }
        let left = (end - now()).div_euclid(86_400) + 1;
        let last: i64 = self.note("reminded").await?.and_then(|v| v.parse().ok()).unwrap_or(i64::MAX);
        // Only the latest one due: someone who sets up email late doesn't get all three at once.
        if let Some(&days) = REMIND.iter().rev().find(|d| left <= **d && left > 0).filter(|d| **d < last) {
            self.save_note("reminded", &days.to_string()).await?;
            self.remind(Some(left)).await?;
        }
        Ok(())
    }
}
