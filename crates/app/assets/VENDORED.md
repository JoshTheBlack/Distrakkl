# Files we didn't write

Each is stored exactly as published and served by the app itself. A test compares them with the checksums below. To add or update one: download it from its official source, check it against the published checksum, read what changed, and record it here.

| File | From | Version | SHA-256 |
|---|---|---|---|
| htmx.js | npm `htmx.org`, `dist/htmx.min.js` | 2.0.11 | d6fdc75f204e6bdefa99b69bf1e6d4ac69b8a364f77929f45c13476b4000f717 |
| sortable.js | npm `sortablejs`, `Sortable.min.js` | 1.15.7 | bf4241bc73fef7f11c59a283a69fe8051cdd31c6d8ff5a2b9ba219e7831fcf76 |

The fonts are Bebas Neue and [Inter](https://github.com/rsms/inter), both under the SIL Open Font License 1.1, whose text for Inter is in [inter-license.txt](inter-license.txt). They came with version 1 of this app: `bebas-neue.woff2` (v16, Latin), `inter-400.woff2` and `inter-700.woff2` (v20, Latin) for the pages, and `inter-bold.ttf` for drawing ranking pictures.

The marks of the services are their own, used to link to them as they ask: `tmdb.svg`, `tmdb-name.svg`, `trakt-name.svg`, `simkl-name.webp`, `discord.svg`, `sonarr.png`, `radarr.png` and `seerr.png`. They came with version 1 too (the last three made smaller), as did `no-poster.webp`, which stands in for a missing poster. `icons.svg` was drawn for this app, `email-logo.png` is `icon.svg` and `wordmark.svg` side by side, and `app-192.png`, `app-512.png` and `app-full.png` are `icon.svg` for phones and computers that install the app.

`distrakt.mp3` is a tune from Contra (Kazuki Muraoka, Hidenori Maezawa and Kiyohiro Sada, for Konami). It came with version 1 and isn't covered by this app's licence.

## What the last check found (22 December 2026)

Both archives matched the SHA-512 checksums published by npm.

**htmx** can evaluate code found in a page (`eval` and `Function`, used by event filters, `hx-on`, `js:` values and script tags in fetched parts). We switch all of it off (`allowEval`, `allowScriptTags`), and the browser's content rules forbid it as well. It keeps copies of visited pages in session storage, which we also switch off, so that nothing stays behind on a shared computer. It only contacts the addresses in the page's own attributes, and `selfRequestsOnly` limits those to this site. It contains no other addresses.

**Sortable** makes no requests, stores nothing and evaluates nothing.
