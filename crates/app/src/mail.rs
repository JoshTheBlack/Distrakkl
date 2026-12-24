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
    invite::Via,
    mail_page::{LOGO, Page, Part},
};
use distrakkl_store::{Stmt, vals};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{
        Attachment, Mailbox, MultiPart, SinglePart,
        header::{ContentType, Header, HeaderName, HeaderValue},
    },
    transport::smtp::{
        authentication::Credentials,
        client::{Tls, TlsParameters},
    },
};
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin, time::Duration};

#[derive(Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    /// User name and password.
    pub login: Option<(String, String)>,
    pub from: String,
}

pub struct Mail {
    pub to: String,
    pub subject: String,
    pub page: Page,
    pub about: About,
    /// Where to stop getting ones like it, for those that aren't about the account itself.
    pub stop: Option<String>,
}

/// What the activity log says about a message once it is sent.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct About {
    /// Such as "the invitation".
    pub what: String,
    /// Who had it sent.
    pub by: String,
    /// Only written down when it goes wrong: what people ask to be sent is their own business.
    pub quiet: bool,
    /// The invitation it carries, and which one of that address's it is.
    pub invite: Option<(String, String)>,
}

impl About {
    pub fn new(by: &str, what: &str) -> Self {
        Self { what: what.into(), by: by.into(), ..Self::default() }
    }
}

pub trait Post: Send + Sync {
    fn send<'a>(&'a self, m: &'a Mail) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

struct Smtp {
    from: Mailbox,
    server: AsyncSmtpTransport<Tokio1Executor>,
}

impl Smtp {
    fn new(Settings { host, port, login, from }: Settings) -> Result<Self, String> {
        let from: Mailbox = from.parse().map_err(|_| "The sender isn't a complete email address.")?;
        let from = Mailbox::new(from.name.or_else(|| Some("Distrakkl".into())), from.email);
        let secure = TlsParameters::new(host.clone()).map_err(|e| e.to_string())?;
        let tls = match port {
            465 => Tls::Wrapper(secure),
            // Port 25 is for a mail server on your own network, which may have no certificate. A
            // password is only ever sent encrypted.
            25 if login.is_none() => Tls::Opportunistic(secure),
            _ => Tls::Required(secure),
        };
        let mut b =
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host).port(port).tls(tls).timeout(Some(Duration::from_secs(20)));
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
            let mut b = Message::builder().from(self.from.clone()).to(to).subject(&m.subject);
            if let Some(stop) = &m.stop {
                b = b.header(Unsubscribe(format!("<{stop}>"))).header(OneClick);
            }
            let png = ContentType::parse("image/png").map_err(|e| e.to_string())?;
            let stop = m.stop.as_deref();
            let page = MultiPart::related()
                .singlepart(SinglePart::html(m.page.html(&m.subject, stop)))
                .singlepart(Attachment::new_inline("logo".into()).body(LOGO.to_vec(), png));
            let message = b.multipart(MultiPart::alternative().singlepart(SinglePart::plain(m.page.text(stop))).multipart(page));
            self.server.send(message.map_err(|e| e.to_string())?).await.map(drop).map_err(|e| e.to_string())
        })
    }
}

/// How long to wait before each new try, in minutes. After the last, a message is given up on.
const TRIES: [i64; 6] = [1, 5, 30, 120, 480, 1_440];

/// For messages someone may not have asked for.
pub const UNEXPECTED: &str = "Weren't expecting this? You can ignore this email. Nothing happens unless someone opens the link.";

/// Days before old passwords are deleted on which their owners are reminded.
const REMIND: [i64; 3] = [30, 7, 1];

impl App {
    /// The way mail is sent, or None when it isn't set up. A rehearsal copy never sends any.
    fn post(&self) -> Option<Result<Box<dyn Post>, String>> {
        let s = self.mail_settings().filter(|_| !self.cfg.rehearsal)?;
        Some(Smtp::new(s).map(|s| Box::new(s) as Box<dyn Post>))
    }

    /// What the server was started with goes before what is entered in the app.
    fn mail_settings(&self) -> Option<Settings> {
        if let Some(s) = &self.cfg.mail {
            return Some(s.clone());
        }
        Some(Settings {
            host: self.setting("smtp_host")?,
            port: self.setting("smtp_port").and_then(|p| p.parse().ok()).unwrap_or(587),
            login: self.setting("smtp_user").zip(self.setting("smtp_password")),
            from: self.setting("mail_from").unwrap_or_default(),
        })
    }

    pub fn sends_mail(&self) -> bool {
        !self.cfg.rehearsal && self.mail_settings().is_some_and(|s| !s.from.is_empty())
    }

    /// Writes down what came of a message, so that a mail server that turns the app away is noticed.
    pub async fn mailed(&self, to: &str, about: &About, done: Result<(), &str>, again: bool) -> Res<()> {
        let (note, what) = match done {
            Ok(()) => (String::new(), format!("Emailed {} to {to}", about.what)),
            Err(why) => {
                let why: String = why.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                let next = if again { "It will be tried again." } else { "It won't be tried again." };
                (why.clone(), format!("Couldn't email {} to {to}. {next} The reason: {why}", about.what))
            }
        };
        if done.is_err() || !about.quiet {
            self.record(&about.by, &what).await;
        }
        if self.note("mail_failed").await?.unwrap_or_default() != note {
            self.save_note("mail_failed", &note).await?;
        }
        Ok(())
    }

    /// Sends one message straight away and says what came of it.
    pub async fn test_mail(&self, u: &User) -> Res<String> {
        let r = self.db.row("SELECT email FROM person WHERE id = ? AND email <> ''", &vals![u.id]).await?;
        let to = r
            .map(|mut r| r.take(0))
            .ok_or_else(|| Fail::bad("Your account has no email address to send a test to. Add one under People."))?;
        let post = self.post().ok_or_else(|| Fail::bad("Enter a mail server and a sender first."))?.map_err(Fail::bad)?;
        let page = Page {
            headline: "Email works.".into(),
            parts: vec![Part::Text("This is a test from Distrakkl. If you can read it, everything is set up as it should be.".into())],
            ..Page::default()
        };
        let m = Mail { to, subject: "Distrakkl can send email".into(), page, about: About::new(&u.name, "a test"), stop: None };
        let done = post.send(&m).await;
        self.mailed(&m.to, &m.about, done.as_ref().map(|_| ()).map_err(|e| e.as_str()), false).await?;
        done.map_err(|e| Fail::new(502, format!("The mail server said: {e}")))?;
        let to = m.to;
        Ok(format!("Sent a test to {to}."))
    }

    pub async fn queue_mail(&self, m: &Mail) -> Res<()> {
        // Messages can hold a link that signs someone in, so they're kept sealed.
        let body = serde_json::to_string(&(&m.page, &m.about)).map_err(|e| Fail::bad("The email couldn't be written.").detail(e))?;
        let body = self.vault.seal("mail", &body);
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
            let gone = Stmt::new("DELETE FROM mail WHERE id = ?", vals![id]);
            let body: Option<(Page, About)> = self.vault.open("mail", r.text(3)).and_then(|b| serde_json::from_str(&b).ok());
            let Some((page, about)) = body else {
                self.db.run(gone).await?;
                continue;
            };
            // Cancelled or replaced while the message waited, so its link leads nowhere.
            if let Some((invite, made)) = &about.invite
                && !self.invite_stands(invite, made).await?
            {
                self.db.run(gone).await?;
                continue;
            }
            let m = Mail { to: r.take(1), subject: r.take(2), page, about, stop: Some(r.take(5)).filter(|s: &String| !s.is_empty()) };
            let done = post.send(&m).await;
            let outcome = done.clone();
            let step = match (done, TRIES.get(tries as usize)) {
                (Err(why), Some(wait)) => {
                    failed += 1;
                    tracing::warn!("a message couldn't be sent and will be tried again: {why}");
                    Stmt::new("UPDATE mail SET tries = tries + 1, due = ? WHERE id = ?", vals![now() + wait * 60, id])
                }
                (Err(why), None) => {
                    failed += 1;
                    tracing::error!("a message was given up on after {} tries: {why}", TRIES.len() + 1);
                    gone
                }
                (Ok(()), _) => {
                    sent += 1;
                    gone
                }
            };
            self.db.run(step).await?;
            let again = (tries as usize) < TRIES.len();
            // The first and the last failure say enough.
            if outcome.is_ok() || tries == 0 || !again {
                self.mailed(&m.to, &m.about, outcome.as_ref().map(|_| ()).map_err(|e| e.as_str()), again).await?;
            }
            if let (Ok(()), Some((invite, made))) = (&outcome, &m.about.invite) {
                self.invite_mailed(invite, made, Via::App).await?;
            }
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
        let page = Page {
            headline: "Your sign-in link.".into(),
            parts: vec![Part::Text(format!(
                "Hello {}. The button below signs you in to Distrakkl and lets you set up how you'll sign in from now on. Everything of yours is still there.",
                r.text(0)
            ))],
            button: Some(("Sign in".into(), link)),
            small: "The link works once and expires in 7 days.".into(),
            footer: UNEXPECTED.into(),
            ..Page::default()
        };
        let about = About::new(&by.name, "a one-time link");
        self.queue_mail(&Mail { to: to.clone(), subject: "Your sign-in link for Distrakkl".into(), page, about, stop: None }).await?;
        Ok(to)
    }

    /// Writes to everyone who still has a password from the previous version. Returns how many.
    pub async fn mail_unswitched(&self, by: &User) -> Res<usize> {
        by.needs_admin()?;
        if !self.sends_mail() {
            return Err(Fail::bad("Set up email in the settings first."));
        }
        let n = self.remind(None, &by.name).await?;
        self.record(&by.name, &format!("Wrote to {n} people about the new way to sign in")).await;
        Ok(n)
    }

    async fn remind(&self, days: Option<i64>, by: &str) -> Res<usize> {
        let people = self
            .db
            .rows(
                "SELECT id, name, email FROM person WHERE old_password IS NOT NULL AND email IS NOT NULL AND email <> '' AND disabled = 0",
                &[],
            )
            .await?;
        for r in &people {
            let link = self.make_ticket(&Ticket { person: Some(r.int(0)), admin: false, name: String::new() }, 7).await?;
            let hello = format!(
                "Hello {}. Distrakkl has a new version, and it no longer uses passwords. Your shows, your history and your rankings came along. Use the button below to choose how you'll sign in.",
                r.text(1)
            );
            let when = days.map(|d| {
                let left = if d == 1 { "a day".into() } else { format!("{d} days") };
                format!("Your old password stops working in {left}. After that you'd need an administrator to let you back in.")
            });
            let page = Page {
                headline: "Set up your new sign-in.".into(),
                parts: [Some(hello), when].into_iter().flatten().map(Part::Text).collect(),
                button: Some(("Choose how to sign in".into(), link)),
                small: format!(
                    "The link works once and expires in 7 days. After that, sign in one last time with your old name and password at {}.",
                    self.cfg.link("/login")
                ),
                ..Page::default()
            };
            let about = About::new(by, "a link to set up their new sign-in");
            self.queue_mail(&Mail { to: r.text(2).into(), subject: "Distrakkl: set up your new sign-in".into(), page, about, stop: None })
                .await?;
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
            self.remind(Some(left), "Distrakkl").await?;
        }
        Ok(())
    }
}
