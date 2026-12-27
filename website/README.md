# RustCord's website

The site at [rustcord.app](https://rustcord.app): static pages on Cloudflare Pages, built by
`build.mjs` (Node 18 or newer, no packages), plus three small Pages Functions.

```
src/layout.html      the frame every page shares (nav, language menu, footer)
src/pages/*.html     home, download, donate, terms, privacy, security, 404
src/i18n/*.json      the strings, one file per language, keyed like en.json
static/              copied as is: styles, script, fonts, icons, screenshots, _headers
lib/github.js        reads releases and stars from GitHub (used by the build and the Functions)
lib/donations.js     reads the donations from Buy Me a Coffee (used by the build)
lib/team-message.js  checks the RustCord team's message (used by the build)
donations.json       the donation goal, and donations whose names stay off the site
functions/           /download/<os>, /api/releases, /api/stars
```

The home, download and donate pages come in 11 languages (English at `/`, the others under
`/de/`, `/ja/` and so on). Terms, privacy and security are English only. A translation whose
`[links]`, `**bold**` or `{placeholders}` don't match English falls back to English, and the
build says so.

## Releases and stars

- `/download/windows`, `/download/macos` and `/download/linux` redirect to that file of the
  newest full release; `?channel=beta` picks the newest beta instead (the newest release if
  no beta is newer). `/download/windows-arm64` and `/download/linux-arm64` do the same for
  the ARM64 files, which releases have from 0.4.53 Beta 1 on (the releases page for one
  without them).
- `/api/releases` returns both channels' tags and dates, and `/api/stars` the star count.

They read GitHub's `releases.atom` feed and its API, and keep each answer for 5 minutes (in
the isolate and in Cloudflare's edge cache). The feed has a version as soon as its tag is
pushed, long before its release is published, so a version only counts once its Windows
installer can be downloaded. Without the feed, stable comes from where `releases/latest`
redirects; with no answer at all, from `build.json`. The build bakes in the numbers a page
shows before its script has fetched fresh ones, and what it shows while the Functions are
off, so each release redeploys the site (see Deploy).

`latest.json` holds the two version numbers and, while there is one, the RustCord team's
message. A running RustCord that looks for updates reads it every 5 minutes, so keep it a static
file (those don't count towards the Functions' daily limit), keep its two keys, `stable` and
`beta`, and keep it under 4 KB, which is all RustCord reads.

A message is written, signed and sent from the maintainer's RustCord, which starts the Website
workflow with it. The build publishes it only if the signature is right (`lib/team-message.js`;
`node lib/team-message.test.mjs` tests that), keeps it in later builds by reading it back from
the live site, and drops it once it has ended.

The home page's changelog shows the newest four releases (a beta drops out once its full
release is out): a sentence from each one's notes and the headings of its lists of changes.
The build reads them from the same feed and keeps them in `dist/build.json` for `--offline`.
A release published after the build goes on top with a link to its notes, from
`/api/releases`, until the next build adds the rest.

The pages load nothing from other sites: the font (Inter, SIL Open Font License, see
`static/fonts/OFL.txt`) and the screenshots (RustCord's demo mode) are served from here, and
there are no analytics or cookies.

## Donations

`/donate` shows the total against the goal, the ten highest amounts and everyone's names, and
the home page has the total on one line. The button in the top bar leads there. PayPal is the
preferred way to donate, so its button comes first, but the numbers and names are only those from
Buy Me a Coffee: donations through PayPal aren't in them, and the page says so. The build reads
the numbers from Buy Me a Coffee's API with the token in `BMC_TOKEN`. Without the token, or when
the API doesn't answer, it takes the ones the live site shows (`/donations.json`), and with
neither the pages leave them out.

A new donation is on `/donate` within about a minute: the page asks `/api/donations`, which
asks Buy Me a Coffee at most every 30 seconds per Cloudflare location, and only while somebody
has the page open. The home page gets its total from the build, so within the hour.

- Only one-time donations count, not memberships, and only those in the currency most of them
  came in. Refunded ones don't.
- A name shows only if the donor's message is public. Donations with a private message, ones
  without a name and names that are an address or an advert count as "without a public name".
  Donations from one e-mail address or under one name are one person. The address itself, the
  name on the payment and the message never reach the site.
- `donations.json` sets the `goal`. While `names` is `false`, the site shows the total and no
  names at all. Its `hide` list takes the IDs (`support_id`) of donations whose names shouldn't
  show.

## Run it locally

```sh
cd website
npm ci --ignore-scripts
node build.mjs
npx wrangler pages dev dist
```

`package.json` is only there for wrangler: `package-lock.json` locks it and every package it
needs to exact versions and checksums, and their install scripts don't run.

`node build.mjs --offline` reuses the release and star numbers from the last build.

## Deploy

Every published release, full or beta, deploys the site from `main` by itself: the
`Website` workflow (`.github/workflows/website.yml`) waits for the release in the feed,
builds and deploys. That keeps the version numbers, downloads and changelog current even
while the account's Functions are off (they stop for the day at Cloudflare's daily limit,
and the pages then show what the build baked in). It also runs every hour, and then
deploys only if the donations or the version numbers on the live site are out of date. After
a change to the site, run the workflow by hand, or deploy from here:

```sh
cd website
npm ci --ignore-scripts
node build.mjs
npx wrangler pages deploy --branch main
```

The workflow's Cloudflare token (secret `CLOUDFLARE_API_TOKEN`) has one permission,
Cloudflare Pages: Edit, and only its deploy step gets it. The Buy Me a Coffee token (secret
`BMC_TOKEN`) can read the donors' e-mail addresses, so only the build step gets that one, and
the `/api/donations` Function, from the Pages project's own secret of the same name
(`npx wrangler pages secret put BMC_TOKEN --project-name rustcord-site`). The workflow's
actions are pinned to commits.

Every static file a page links (`/styles.css?v=…`, `/img/…?v=…`) carries a hash of its
content, so browsers can keep them for a year and still get each new version.

The design follows [T3 Code's site](https://t3.codes); see `THIRD-PARTY.md` for its licence
and the others.
