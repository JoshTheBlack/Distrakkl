# Working on Distrakkl

In order of importance: security, speed, efficiency (image, memory, disk), clean and correct code, parts that can be swapped, an API that can do everything the pages can, and no JavaScript where the server can do the job.

## Where things are

| | |
|---|---|
| `crates/rules` | Decisions without a database or network: filters, dates, months, post templates, calendar feeds. Tests live beside the code |
| `crates/store` | The database: tables in `schema.rs`, one file per driver |
| `crates/app/src/*.rs` | What the app can do, as methods on `App`. Each checks who may do it |
| `crates/app/src/web` | Pages: read a form, call `App`, draw HTML |
| `crates/app/src/api` | The same actions over JSON |
| `crates/app/src/sources` | TMDB, Simkl and Trakt |

## Rules

- **Pages and API call the same method.** Nothing is decided in `web` or `api`. A new form needs an operation too; a test compares the two.
- **Writes are one batch, all or nothing** (`Db::batch`). To act on something that was read, put the condition in the SQL and use `Stmt::expect`.
- **SQL has to work on SQLite, PostgreSQL and MySQL**, with `?` for values. Never put a value in the text.
- **Requests to an address someone entered go through `net.rs`**, which refuses private addresses unless allowed.
- **Secrets are sealed with `Vault`** and never logged, shown again or sent back.
- **Every form carries `csrf(u)`.** No inline scripts or styles: the content policy blocks them.
- **Titles are shared, everything about a person is private.** Queries for personal data always name the person.
- Someone without permission gets the same answer as for something that doesn't exist.
- Text people read is plain and short. Comments say why, not what, and don't point to planning documents.
- Files we didn't write are recorded with a checksum in `crates/app/assets/VENDORED.md`.

People keep their data in version 2, so a change to `schema.rs` has to work on the database they have. New tables make themselves when the app starts. For anything else, raise `SCHEMA` in `main.rs` and add the step there; an older version then refuses that database, so don't raise it for a new table.

## Commands

`dev/setup.sh` once, then `dev/start.sh <name>` to try the app and `dev/check.sh` before committing. Nothing needs to be installed besides Docker.
