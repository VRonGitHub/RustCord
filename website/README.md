# RustCord's website

The site at [rustcord.app](https://rustcord.app): static pages on Cloudflare Pages, built by
`build.mjs` (Node 18 or newer, no packages), plus a few small Pages Functions.

```
src/layout.html      the frame every page shares (nav, language menu, footer)
src/pages/*.html     home, download, donate, terms, privacy, security, 404
src/i18n/*.json      the strings, one file per language, keyed like en.json
static/              copied as is: styles, script, fonts, icons, screenshots, _headers
lib/github.js        reads releases and stars from GitHub (used by the build and the Functions)
lib/donations.js     reads the donations from Buy Me a Coffee (used by the build and a Function)
lib/paypal.js        counts the donations through PayPal (used by the Functions)
lib/discord.js       connects a donor's Discord account and gives them the role (the same)
lib/ram.js           the RAM leaderboard in RustCord's settings (used by a Function)
schema.sql           the database those three are in (Cloudflare D1)
lib/team-message.js  checks the RustCord team's message (used by the build)
donations.json       what the donation goal is made of, and donations whose names stay off the site
functions/           /download/<os>, /api/releases, /api/stars, /api/donations, /api/paypal,
                     /api/discord, /api/ram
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
workflow with it. One for everyone stands in the file as `message`. One that leaves out the people
who are in a server already, or have said no to it (a question whether they want to join, say),
stands there as `invitation`: versions of RustCord before 0.4.68 only read `message`, and would
show it to all of them. The build publishes either only if the signatures are right and it knows
everything in it (`lib/team-message.js`; `node lib/team-message.test.mjs` tests that), keeps it in
later builds by reading it back from the live site, and drops it once it has ended.

The home page's changelog shows the newest four releases (a beta drops out once its full
release is out): a sentence from each one's notes and the headings of its lists of changes.
The build reads them from the same feed and keeps them in `dist/build.json` for `--offline`.
A release published after the build goes on top with a link to its notes, from
`/api/releases`, until the next build adds the rest.

The pages load nothing from other sites: the font (Inter, SIL Open Font License, see
`static/fonts/OFL.txt`) and the screenshots (RustCord's demo mode) are served from here, and
there are no analytics. The one cookie is set by "Connect Discord" on the way to Discord and
lasts ten minutes at most: it shows that the answer coming back belongs to the same visitor.

## Donations

`/donate` shows the total against the goal, what the goal is made of, the ten highest amounts and
everyone's names, and the home page has the total on one line. The button in the top bar leads
there, and so does the one in the repository's README. PayPal is the preferred way to donate, so
its button comes first. It leads to `/donate/paypal`, where donors can connect Discord before they
pay (see Discord below). The build reads the numbers from Buy Me a Coffee's API with the token in
`BMC_TOKEN`. Without the token, or when the API doesn't answer, it takes the ones the live site
shows (`/donations.json`), and with neither the pages leave them out.

A new donation is on `/donate` within about a minute: the page asks `/api/donations`, which
asks Buy Me a Coffee at most every 30 seconds per Cloudflare location, and only while somebody
has the page open. The home page gets its total from the build, so within the hour.

- Only one-time donations count, not memberships, and only those in the currency most of them
  came in. Refunded ones don't.
- A name shows only if the donor's message is public. Donations with a private message, ones
  without a name and names that are an address or an advert count as "without a public name".
  Donations from one e-mail address or under one name are one person. The address itself, the
  name on the payment and the message never reach the site.
- `donations.json` lists a year's `costs`, in whole US dollars before tax. Together they are the
  goal, and donations cover them in that order: each gets a tick once the total reaches its end, on
  the bar and in the list under it. A cost with `months` is paid that often: the bar is cut at
  every month, and each covered one has a tick too. Each `id` has its name and text in
  `src/i18n/*.json` (`donate.costs.<id>` and `<id>Text`). Donations are never set back to zero, so
  the next year's costs come on top of these.
- While `names` is `false`, the site shows the total and no names at all. The `hide` list takes
  the IDs (`support_id`) of donations whose names shouldn't show.

### PayPal

PayPal reports each payment by itself: its "instant payment notifications" (Account Settings →
Notifications) go to `https://rustcord-site.pages.dev/api/paypal/<key>`, the same Function under
the Pages project's own address: PayPal can't connect to rustcord.app (its history says "Retrying",
without a response code). The key is the project's secret `PAYPAL_KEY`. The Function asks PayPal whether the message is genuine, then keeps the
amount in a D1 database (`schema.sql`), in dollars at the European Central Bank's rate of the day.
When something doesn't answer, PayPal sends the message again, for up to four days.

- Payments through a button count, one-time and monthly ones: PayPal calls a donation the same as
  a purchase through a Buy Now button, so an account that sells things needs a stricter check in
  `lib/paypal.js`. Money sent by friends and payments in a shop don't count.
- PayPal holds some payments for days or weeks ("Not available yet"). They count from the start, and
  are taken out again if PayPal cancels them.
- A refund or a chargeback takes the donation out of the total again.
- Only payments to the PayPal account of the first donation count. After a move to another
  account, set `receiver` in the rows there are to the new account's merchant ID.
- The name on the payment isn't kept or shown: nobody chose to show that one. Who connected
  Discord is shown under their name there, everyone else counts as "without a public name". One
  Discord account is one person; the same name on Buy Me a Coffee can be somebody else.
- Both the name and the role take $1 (`LEAST` in `lib/paypal.js`, which the pages show too). All
  donations of one Discord account count together for it, and less than that counts as "without a
  public name". The site checks it because PayPal's Donate button has no minimum: it only knows any
  amount, one fixed amount, or three suggested ones and any other. A donation made in dollars comes
  in at PayPal's own exchange rate when the account is in another currency, so 90 cents at the
  European Central Bank's rate are enough.
- `GET /api/paypal` answers with the count, the total and what the donate page shows of the donors,
  for the build. A preview of the site has
  no database, so it can't change them.
- To take a payment out by hand: `npx wrangler d1 execute rustcord-donations --remote --command
  "DELETE FROM payments WHERE id = '<transaction number>'"`.

### Discord

"Connect Discord" (`/api/discord/connect`) asks Discord who the donor is and whether they may be
added to the server. The answer goes into the `donors` table under a random code, and the code
goes to PayPal in the link. When PayPal reports the payment, the code comes back with it: from $1 on,
the donor's display name goes onto the site, and Discord adds them to the server with the donor role,
or gives them the role if they are in it already. A payment without a code counts all the same.

- It takes a Discord application with a bot, but no bot has to run or be hosted. The bot has to be
  in the server with the permissions Create Invite and Manage Roles, and its own role has to stand
  above the donor role in the server's list of roles.
- `wrangler.toml` has the application's ID, the server's and the role's (`DISCORD_ID`,
  `DISCORD_GUILD`, `DISCORD_ROLE`). The Pages project's secrets are `DISCORD_SECRET`, the
  application's client secret, and `DISCORD_TOKEN`, the bot's token. The application's redirect is
  `https://rustcord.app/api/discord/callback`. While one of the five is
  missing, "Connect Discord" leads straight to PayPal.
- `donors.role` says `given`, or what Discord answered when it refused. Such a donor needs the role
  by hand.
- Discord's permission to add somebody is deleted and handed back once it's used. Whoever connects
  and doesn't donate is deleted after a week, when the next donor connects.
- To take a name off the site: `npx wrangler d1 execute rustcord-donations --remote --command
  "UPDATE donors SET name = '' WHERE discord = '<their user ID>'"`. It's gone within the hour, or
  at once after a run of the workflow.

`node --no-warnings lib/paypal.test.mjs` tests PayPal and Discord.

## The RAM leaderboard

Settings → RAM Leaderboard in RustCord shows who runs it with the least memory, everybody with
their record, one list per system. Nobody is on it who didn't join there. It uses the Discord
application above.

- `POST /api/ram/join` puts somebody on it. RustCord asks Discord to confirm the account to the
  application (scope `identify`) and passes Discord's code on with a random secret of its own. The
  name and the picture come from Discord, so nobody can choose what shows, and the site hands
  Discord's permission back at once. Only the secret's SHA-256 is kept.
- `POST /api/ram` brings somebody's lowest average with that secret, a few times a day (`mb`, and
  `low` for one below 10 MB besides). A lower one than the last takes its place, a higher one only
  says that they are still there, so versions of RustCord that send their latest average instead
  lose no record either. One within 50 minutes of the last changes nothing, unless it's a new
  record: that counts after nine minutes, and the answer before is 429, so that it's sent again.
- `POST /api/ram/leave` deletes the row.
- `GET /api/ram` is the list: the best 100 of each system with when their record came, and how
  many people have each whole number of megabytes, from which everybody else's RustCord works out
  their place. Records below 10 MB come apart (`low`) and only show under "Any number". Somebody
  can have one of each, and `also` counts them, so that nobody counts twice there. It's made
  at most every ten minutes and kept in one row, and Cloudflare keeps the answer for five.
- IDs, hashes and numbers each have to match exactly, only small JSON posts are read, a name
  that is an address or an advert stays off it, and an account has to be 30 days old. RustCord
  checks what comes back once more.
- The averages come from people's own computers, so somebody who changes RustCord's code can send
  a wrong one. To take an account off the list, which keeps working after they join again: `npx
  wrangler d1 execute rustcord-donations --remote --command "INSERT INTO ram_hidden VALUES
  ('<their user ID>')"`. It's gone within a quarter of an hour.
- Somebody whose RustCord sends nothing for 14 days is off the list, and deleted after 30.
- The database from before 0.4.67 needs three more columns: `npx wrangler d1 execute
  rustcord-donations --remote --command "ALTER TABLE ram ADD COLUMN recorded INTEGER; ALTER TABLE
  ram ADD COLUMN low REAL; ALTER TABLE ram ADD COLUMN low_at INTEGER"`, before this version of the
  site is deployed. The old one doesn't mind them.

`node --no-warnings lib/ram.test.mjs` tests it.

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
