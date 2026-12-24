# Swapping a part

Databases, file storage, email and invitations each sit behind a small interface. The rest of the app doesn't know which one is in use.

## Another database

Everything is in `crates/store`.

1. Implement `Driver` from [driver.rs](../crates/store/src/driver.rs): run a query, run a batch, create a table, and say which SQL dialect it speaks and how many values fit in one statement. [sqlite.rs](../crates/store/src/sqlite.rs) and [remote.rs](../crates/store/src/remote.rs) are the examples.
2. Choose it in `Db::connect` in [lib.rs](../crates/store/src/lib.rs), by the start of the address in `DATABASE_URL`.
3. Make the tests in [contract.rs](../crates/store/tests/contract.rs) pass. The driver is finished when they do.

**A batch applies completely or not at all**, and is the only way to write. There is no way to read and write inside one open transaction, because some hosted databases can't do that. Three things are easy to get wrong:

- `Stmt::expect` undoes the whole batch when a statement touches a different number of rows. Without interactive transactions, add a statement after it that fails if the last change count is wrong.
- When the database undoes a batch because it clashed with another, run it again. Several drivers clash with themselves forever if they simply retry, so `remote.rs` runs the second attempt with nothing else going on.
- Text keys tell upper and lower case apart, in every database.

**Cloudflare D1** was a goal of this design but hasn't been built or tried. It speaks SQLite's dialect, its batches are all-or-nothing, and it allows 100 values in a statement. It is reached over HTTPS, so expect every page to be slower.

## Another place for files

Implement `Files` from [storage.rs](../crates/app/src/storage.rs) (put, get, delete) and choose it in `files` in [main.rs](../crates/app/src/main.rs). Settings come from the environment, in [config.rs](../crates/app/src/config.rs). On a rehearsal copy, wrap it in `Kept` so that it can't delete the real files.

## Another way to send email

Implement `Post` from [mail.rs](../crates/app/src/mail.rs), which sends one message, and add its settings to the list in [settings.rs](../crates/app/src/settings.rs). The queue and retries are handled outside it, and [mail_page.rs](../crates/app/src/mail_page.rs) turns a message into HTML and plain text. Most services, Mailgun included, already work through SMTP.

## Invitations at another provider

Add it to `Provider` in [invite.rs](../crates/app/src/invite.rs): the calls that create and cancel an invitation, and the link to send. OpenID Connect has no standard for this. Signing in needs no code for a new provider.
