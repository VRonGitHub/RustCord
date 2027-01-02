# RustCord registry

The small service behind the RustCord badge. It keeps one row per RustCord user:

| column   | what it is                                                          |
| -------- | ------------------------------------------------------------------- |
| `k`      | SHA-256 of `rustcord-user:<Discord user ID>` (never the ID itself)  |
| `joined` | when that user first showed up (the service's clock, Unix seconds)  |
| `seen`   | their last hello (every hour while RustCord is open)                |
| `hidden` | "Show that I use RustCord" turned off (`seen` is then only a day)   |
| `owner`  | SHA-256 of the secret of the RustCord that claimed the row          |

Nothing else is stored: no names, tokens, IP addresses or messages. The secret is a random value
RustCord makes on the user's PC (one per account, worked out from one per install, so two accounts
on one PC can't be told apart by it); it is not a Discord login. The rows live in a private
database that only this service can open, and the service never hands out a list of them: a client
can only ask about users whose IDs it already has (the profiles it is drawing, 50 at a time).
To stop floods, Cloudflare counts how often a network asks in the current minute; that count isn't
written down anywhere. `registry.mjs` is the whole protocol.

## Try it locally

```bash
node server/dev.mjs
```

Then start RustCord with `RUSTCORD_REGISTRY_URL=http://127.0.0.1:8787`. Tests: `node --test server/test.mjs`.

## Put it online (Cloudflare Workers, free plan)

You need a Cloudflare account (free, no card). From this folder:

1. `npx wrangler login` (opens the browser to sign in)
2. Copy `wrangler.example.toml` to `wrangler.toml` (that copy stays on your PC: it is in
   `.gitignore`). `npx wrangler d1 create rustcord-registry`, then paste the `database_id` it
   prints into it
3. `npx wrangler d1 execute rustcord-registry --remote --file=schema.sql`
4. `npx wrangler deploy` (prints the address, like `https://rustcord-registry.<you>.workers.dev`)

Build RustCord with that address in the `RUSTCORD_REGISTRY_URL` environment variable, or put it
on the first line of a file `registry-url.local` in the repository root (also in `.gitignore`),
which `build-installer.cmd` reads. A build without either has no registry.

If the account can't register a `workers.dev` subdomain (step 4 fails), give the Worker an address
on a domain of yours that is on Cloudflare (`routes` in `wrangler.toml`), which is the better one
anyway: that domain's own rules work in front of it. Without a domain, deploy it as a Pages project,
which gets a `pages.dev` address but can't count requests: copy `pages/wrangler.example.toml` to
`pages/wrangler.toml` with the same `database_id`, then from `server/pages`: `npx wrangler pages
project create rustcord-registry --production-branch main --force` and `npx wrangler pages deploy
--branch main --force` (the latter again to publish a change).

## What it does not do

- **It can't prove who is who.** A hello is not tied to a Discord login (that would mean sending
  Discord tokens to this service, which RustCord never does). What it does instead: a row belongs
  to the first RustCord that sends a secret with it, and from then on only that secret can say
  hello for it or hide it. So nobody can take down someone else's badge, or show one again that was
  switched off. What's left: someone who writes their own client can still claim a key that has no
  row yet, and so give a badge to a person who doesn't use RustCord; and since their hello for a
  hidden row is refused, they can tell that it is hidden. A join date can't be changed once it
  exists.
- **A lost secret waits 30 days.** A RustCord reinstalled with its settings deleted, or a second PC
  on the same account, has another secret: its hellos get 403 while the first one still says hello,
  or bye (with the badge off it does at every start). Once the first one has said nothing for 30
  days, the next secret claims the row, with its join date, or a new one if the row was hidden.
- **Rows from before owners** (RustCord 0.4.47 and older send no secret) belong to the first secret
  that says hello or bye for them. A row such a version hid starts over with a new date when shown
  again, because the service can't tell its owner from anyone else.
- **It can be asked about anyone.** Whoever has a list of Discord user IDs can ask which of them
  use RustCord and when they were last seen. That is what the badge shows anyway, and why
  "Show that I use RustCord" is off until you turn it on.
- **It turns floods away, but it still answers them.** A network gets 120 requests a minute and 10
  new rows, all networks together 120 new rows (`ratelimits` in `wrangler.toml`), and after that 429
  until the minute is over, before anything is read or written. RustCord asks again later by itself.
  Each of those answers still counts as a request on Cloudflare's bill. To stop a flood before that,
  add a rate-limiting rule to your domain, and a spending limit for Workers to the account.
- **Size.** Every hello and lookup is a request, and Cloudflare's free plan allows 100,000 a day for
  the whole account (the website's Functions share them); D1's allows 100,000 row writes. Past the
  limit, they stop until 00:00 UTC. Each answer tells RustCord how often to say hello
  (`HELLO_EVERY` in `registry.mjs`, an hour): a user open all day sends 24 hellos, so roughly 3,000
  all-day users fit, less their lookups. The paid plan has no such end: it includes 10 million
  requests a month and bills what goes past them. Raise `HELLO_EVERY` and redeploy to shed load
  without a new RustCord; versions up to 0.4.51 ignore it and say hello every 5 minutes.
