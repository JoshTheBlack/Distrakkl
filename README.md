# Distrakkl

A calendar of TV premieres and films, a tracker for what you're watching, and tier lists for ranking it all. You run it yourself, for as many people as you like.

- **Calendar.** New shows, season premieres, finales, every episode, or films, by day, week or month. Mark a title as watching, or hide it. Filter by genre, language, country and network, save views, or subscribe from Google Calendar. A button lists what is new since you last looked. Shared pages come with a picture of the month for Discord and other sites.
- **Distrakt.** A month board of what you're watching, what starts and ends, and what to catch up on. It writes your monthly post for Discord, in your own wording and split to fit.
- **Ranker.** Drag shows, seasons or films into tiers, or answer "which is better?" questions and let it work out the place. Lists can share one pool of titles.
- **Linked accounts.** Bring in your watch history from Trakt and Simkl. If you ask for it, what you mark as watching is also added to your watchlist on Trakt, Simkl or TMDB. Nothing else is ever changed there, and it is off until you switch it on.
- **Sonarr, Radarr and Seerr.** Send a title to your server with one button.
- **An API for everything.** Whatever a person can do on the pages, a program can do with a key. The app describes it at `/api/docs`.

It is one 20 MB container that uses around 10 to 20 MB of memory. SQLite is built in; PostgreSQL, MySQL and MariaDB also work.

## Start it

You need Docker, a free [TMDB key](https://www.themoviedb.org/settings/api), and an address with HTTPS in front of the app. Only `http://localhost` works without HTTPS.

1. Copy [compose.yml](compose.yml) and [.env.example](.env.example) to a folder. Rename the second to `.env` and fill in `APP_URL` and `APP_KEY`.
2. Run `docker compose up -d`.
3. Run `docker compose logs`. It shows a link that makes you the first administrator. If you set an administrators' group (below), just sign in instead.
4. Under **Admin**, enter your TMDB key. The calendar fills within a minute or so, and details follow in the background.

**Keep `APP_KEY` safe.** It encrypts saved keys and logins. Without it they can't be read, and have to be entered again.

## Signing in

There are no passwords.

**With a sign-in provider.** Any OpenID Connect provider works; Authentik and Pocket ID are tested. Create a client there with the values below, then enter it under **Admin**, **Signing in** and sign in with it once to switch over. You can also set the `OIDC_` values in `.env`, which can't then be changed in the app.

| | |
|---|---|
| Redirect address | `https://<your address>/auth/callback` |
| Address after signing out | `https://<your address>/login` |
| Back-channel logout address | `https://<your address>/auth/backchannel-logout` |
| Scopes | `openid`, `profile`, `email`, `groups`, `offline_access` |

Everyone the provider lets in can use the app, so limit access there. If people can sign up there themselves, enter that page as **Sign-up page at the provider** and the sign-in page gets a **Sign up** button. The provider decides who may, and tells those who may not. Members of the administrators' group are administrators. The app checks with the provider every five minutes, so losing the group or the account takes effect within that time.

In Authentik, the provider also needs the grant types *authorization code* and *refresh token*, and the `offline_access` scope.

New people get their user name from `preferred_username`, changed a little when it's taken or has unusual characters in it, and are called what `name` says. If people sign up at the provider through Discord, it can also send `discord_username`, which administrators see on that person's page, and `picture`, an address at `cdn.discordapp.com` that is copied once as their first profile picture. They can fetch it again from their account page.

**Without one.** People sign in with passkeys, and administrators make links to invite others.

**Nobody can get in any more?** `docker compose exec distrakkl /distrakkl sign-in-link <user name>` prints a link that adds a new passkey. Without a user name, it makes a new administrator. With a provider, fix the access there. If the provider itself is gone and it was entered in the app, `/distrakkl use-passkeys` and a restart go back to passkeys.

### Inviting people

Administrators can invite people from the app. With passkeys, that is a link that works once.

With Authentik or Pocket ID, fill in **Admin**, **Invitations**, and press *Test*. It needs a key that may only create invitations; never use an administrator's. The `INVITE_` values in [.env.example](.env.example) do the same from outside the app. When email is set up, under **Admin**, **Email** or with the `SMTP_` values, the app sends the invitation itself. **People** lists everyone who was invited and isn't here yet, to send it again or cancel it.

## Trakt and Simkl

Both are optional, and an administrator sets them up under **Admin**, **Title information**. Create an app at [trakt.tv](https://trakt.tv/oauth/applications) or [simkl.com](https://simkl.com/settings/developer) with the redirect address `https://<your address>/auth/trakt/callback` or `https://<your address>/auth/simkl/callback`.

Without a Trakt client ID, the app never contacts Trakt.

Linking TMDB, for its watchlist, needs no redirect address. It does need the long key, which TMDB calls the *API Read Access Token*, instead of the short one.

## Moving from Distrakkl 1.3

Only versions 1.3.2 and 1.3.3 can be brought over, so update to one of them first.

1. Stop the old app and **make a copy of its data folder**.
2. The old container ran as root and this one doesn't, so hand the folder over: `chown -R 65532:65532 <folder>`.
3. Set `APP_URL` and keep `ENCRYPTION_KEY` as it was (the old `PUBLIC_BASE_URL` name works too). Point your reverse proxy at port **8080** instead of 8000.
4. Start this version on the same folder. It reads `app.db`, writes everything to a new `distrakkl.db`, and says in the log what it brought over and what it couldn't. This takes a few seconds.
5. If you use a sign-in provider, register the addresses above. For passkeys, the web address must stay the same.

Moving to a sign-in provider? People can connect it on their account page in version 1 first, however they sign in there, and that comes along. Anyone else uses their old password once more, to connect their account to the provider or to add a passkey, or a one-time link from an administrator if they signed in with Plex, Trakt or Simkl. An administrator can also connect an account by hand, on that person's page under **Admin**, with the ID the provider has for them (`sub`). An old password is deleted once it's used, and any that are left are deleted after 90 days.

`app.db` isn't changed. To go back, start the old version on it again; anything done in the new version since then stays behind. Once you're happy, delete `app.db`, because it still holds the old passwords in hashed form.

## Try changes on a copy

Set `REHEARSAL=true` on a second container with a **copy** of the data. It reads new dates as usual but changes nothing elsewhere: it sends no email, leaves people's Trakt, Simkl and TMDB logins alone, and adds nothing to your servers. Administrators can also look at it as any other person. Never set this on the real one.

## Back up

Back up the data folder and `APP_KEY`. To copy a running SQLite database safely, use `sqlite3 distrakkl.db ".backup copy.db"`, or stop the app first. For another database, use its own tools, and still back up the folder: uploaded pictures are in it, unless you use S3 storage.

## Change the key

Put a new key in `APP_KEY` and the earlier one (`ENCRYPTION_KEY`, if you came from version 1) in `APP_KEY_PREVIOUS`, then restart. Everything saved moves to the new key as the app starts. The log and the overview under Administration then say that `APP_KEY_PREVIOUS` can be removed.

## Develop

Only Docker is needed. [CLAUDE.md](CLAUDE.md) says how the code is organised, and [docs/drivers.md](docs/drivers.md) how to add a database, file storage or way to send email.

```sh
dev/setup.sh       # the build container and the databases to test against
dev/start.sh test  # builds and starts the app at http://localhost:8090
dev/check.sh       # everything that has to pass before a change goes in
```

## Credits

This product uses the TMDB API but is not endorsed or certified by TMDB. Calendar data also comes from Simkl and, when set up, Trakt.

The code is under the [MIT license](LICENSE). What others wrote is listed in [VENDORED.md](crates/app/assets/VENDORED.md).
