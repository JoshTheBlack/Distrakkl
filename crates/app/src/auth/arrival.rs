//! What a new person starts with: a user name nobody else has, and a picture if the provider names
//! one. Also what is kept of their Discord account.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    net, pictures,
};
use distrakkl_store::{Db, Stmt, vals};
use std::{sync::Arc, time::Duration};
use url::Url;

/// How long signing in may wait for a picture. A slower one arrives after the first page.
const PATIENCE: Duration = Duration::from_secs(3);

/// The part of a wish that can be a user name: small letters, digits and a few signs. Empty when
/// there isn't a letter or digit in it, as in a name of nothing but emoji.
fn usable(wish: &str) -> String {
    let mut out = String::new();
    for c in wish.trim().to_lowercase().chars() {
        if c.is_alphanumeric() || "._@+-".contains(c) {
            out.push(c);
        } else if c.is_whitespace() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(80).collect();
    if out.contains(char::is_alphanumeric) { out } else { String::new() }
}

/// A user name from what the provider says, or else from someone's name.
pub(super) fn handle_from(wish: &str, name: &str) -> String {
    [wish, name].into_iter().map(usable).find(|h| !h.is_empty()).unwrap_or_else(|| "person".into())
}

/// The user name itself when it's free, or else the first free one with a number after it.
pub(super) async fn free_handle(db: &Db, base: String, id: i64) -> Res<String> {
    let mut handle = base.clone();
    for n in 2..50 {
        if db.count("SELECT COUNT(*) FROM person WHERE handle = ?", &vals![&handle]).await? == 0 {
            return Ok(handle);
        }
        handle = format!("{base}-{n}");
    }
    Ok(format!("{base}-{id}"))
}

/// The address of a picture, if it is one Discord keeps. A provider may pass on any address at all,
/// such as one the person typed, and those aren't fetched.
pub(super) fn discord_picture(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let theirs = url.scheme() == "https" && url.host_str() == Some("cdn.discordapp.com") && url.port().is_none();
    (theirs && url.username().is_empty() && url.password().is_none()).then_some(url)
}

impl App {
    /// Gives someone without a picture the one their claims name. Signing in goes on whatever comes of it.
    pub(super) async fn welcome_picture(self: &Arc<Self>, person: i64, url: Url) {
        let app = self.clone();
        let work = tokio::spawn(async move {
            if let Err(f) = app.fetch_picture(person, url).await {
                f.log();
            }
        });
        let _ = tokio::time::timeout(PATIENCE, work).await;
    }

    async fn get_from_discord(&self, url: Url) -> Res<Vec<u8>> {
        // Discord takes a picture away once its owner has another, and only signing in tells the new address.
        let failed = |e: String| {
            Fail::new(424, "Discord doesn't have that picture any more, or isn't answering. Sign out, sign in with Discord, and try again.")
                .detail(e)
        };
        let r = self.net.trusted().get(url).send().await.and_then(|r| r.error_for_status());
        let r = r.map_err(|e| failed(e.without_url().to_string()))?;
        net::read(r, pictures::MOST).await.map_err(failed)
    }

    async fn fetch_picture(&self, person: i64, url: Url) -> Res<()> {
        if self.db.count("SELECT COUNT(*) FROM person WHERE id = ? AND picture IS NULL", &vals![person]).await? == 0 {
            return Ok(());
        }
        let name = self.store_picture(self.get_from_discord(url).await?).await?;
        // They may have chosen one themselves meanwhile, and that one stays.
        let sql = "UPDATE person SET picture = ? WHERE id = ? AND picture IS NULL";
        if self.db.run(Stmt::new(sql, vals![&name, person])).await? == 0 {
            let _ = self.files.delete(&name).await;
        }
        Ok(())
    }

    /// The address of someone's picture at Discord, as it was when they last signed in.
    pub async fn discord_picture_of(&self, u: &User) -> Res<Option<String>> {
        let sql = "SELECT remote FROM link WHERE person = ? AND service = 'discord'";
        Ok(self.db.row(sql, &vals![u.id]).await?.map(|r| r.text(0).to_string()).filter(|a| discord_picture(a).is_some()))
    }

    async fn picture_at_discord(&self, u: &User) -> Res<Vec<u8>> {
        let url = self.discord_picture_of(u).await?.as_deref().and_then(discord_picture);
        let url =
            url.ok_or_else(|| Fail::bad("The sign-in provider didn't name a Discord picture of yours. You can upload one instead."))?;
        self.get_from_discord(url).await
    }

    /// What `picture_from_discord` would take over, to look at first.
    pub async fn preview_from_discord(&self, u: &User) -> Res<Vec<u8>> {
        self.draw_picture(self.picture_at_discord(u).await?).await
    }

    /// Takes over someone's picture from Discord, in place of the one they have.
    pub async fn picture_from_discord(&self, u: &User) -> Res<()> {
        self.set_picture(u, self.picture_at_discord(u).await?).await
    }

    /// Keeps someone's name at Discord as the provider gives it, for administrators to see, and
    /// where their picture is. Neither is ever used to tell who somebody is.
    pub(super) fn keep_discord(&self, person: i64, name: Option<&str>, picture: Option<&str>) -> Vec<Stmt> {
        let columns = ["person", "service", "remote", "name", "secret", "expires", "progress", "synced", "lists"];
        let row = name.map(|n| vals![person, "discord", picture.unwrap_or_default(), n, "", 0, "{}", 0, 0].to_vec());
        self.db.upserts("link", &columns[..2], &columns, row.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_nickname_gives_a_user_name() {
        let f = |wish: &str| handle_from(wish, "");
        for good in ["josh", "josh.the_black", "_josh_", "a@b.test", "élodie", "名前"] {
            assert_eq!(f(good), good);
        }
        assert_eq!(f("  Josh  The Black "), "josh-the-black");
        assert_eq!(f("🔥 Josh 🔥"), "josh");
        assert_eq!(f("Josh/../<b>\u{202e}\n"), "josh..b");
        assert_eq!(f(&"x".repeat(500)), "x".repeat(80));
        assert_eq!(handle_from("🔥🔥", "Anna B"), "anna-b");
        for nothing in ["", "   ", "🔥", "...", "- -"] {
            assert_eq!(f(nothing), "person", "{nothing:?}");
        }
    }

    #[tokio::test]
    async fn a_taken_user_name_gets_a_number() {
        let dir = std::env::temp_dir().join(format!("distrakkl-handles-{}", crate::ids::next()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::connect(&format!("sqlite:{}", dir.join("t.db").display())).await.unwrap();
        db.create_schema().await.unwrap();
        for (id, wanted) in [(1, "josh"), (2, "josh-2"), (3, "josh-3")] {
            let handle = free_handle(&db, handle_from("Josh", ""), id).await.unwrap();
            assert_eq!(handle, wanted);
            let sql = "INSERT INTO person (id, name, handle, admin, disabled, zone, prefs, created, seen) VALUES (?, 'Josh', ?, 0, 0, 'UTC', '{}', 0, 0)";
            db.run(Stmt::new(sql, vals![id, handle])).await.unwrap();
        }
        assert_eq!(free_handle(&db, "anna".into(), 4).await.unwrap(), "anna");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pictures_only_come_from_discord() {
        assert!(discord_picture("https://cdn.discordapp.com/guilds/1/users/2/avatars/a.png?size=256").is_some());
        for bad in [
            "",
            "http://cdn.discordapp.com/a.png",
            "https://cdn.discordapp.com.evil.test/a.png",
            "https://cdn.discordapp.com@evil.test/a.png",
            "https://me:pw@cdn.discordapp.com/a.png",
            "https://cdn.discordapp.com:8443/a.png",
            "https://media.discordapp.net/a.png",
            "https://192.168.1.1/a.png",
            "data:image/png;base64,AAAA",
        ] {
            assert!(discord_picture(bad).is_none(), "{bad}");
        }
    }
}
