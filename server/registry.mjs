// The RustCord user registry: who uses RustCord, since when, and when they
// were last seen. This file is the whole protocol; `worker.mjs` runs it on
// Cloudflare (rows in a private D1 database), `dev.mjs` on your own machine.
//
//   POST /v1/hello   {"key": "<64 hex>", "secret": "<64 hex>"}  register (first time) + mark as seen
//   POST /v1/bye     {"key": "<64 hex>", "secret": "<64 hex>"}  hide that row (the badge setting, off)
//   POST /v1/lookup  {"keys": ["<64 hex>", …]}                   are these RustCord users? (50 at most)
//
// Requests are sent with content-type: application/json (anything else gets
// 415). Every answer is {"now": <unix s>, "every": <s>, "users": {"<key>":
// [joined, seen]}} with only the keys that were asked about (hello: your own).
// There is no way to list the rows: you can only ask about a user whose ID you
// already have.
//
// `every` is how often a RustCord should say hello, and how long it keeps a
// lookup's answer: the service's way to ask for fewer requests without a new
// RustCord. Versions up to 0.4.51 ignore it and say hello every 5 minutes.
//
// A key is the SHA-256 of "rustcord-user:<Discord user ID>", made by the
// client: the service never sees an ID. The join date is this service's own
// clock at the first hello, so a client can't claim an older one.
//
// A row belongs to the first RustCord that sends a secret with it (only a
// hash of the secret is kept). After that, only that secret can say hello for
// the row or hide it; anyone else gets 403 (see `afterHello` and `afterBye`
// for the exceptions). The secret is RustCord's own, made on the user's PC:
// nothing here is a Discord login, so the service still can't tell whose ID
// a key is, and a key nobody has claimed can still be claimed by anyone.
// Requests without a secret come from RustCord versions older than this
// rule, and only reach rows that no secret has claimed yet.
//
// Whoever asks for far more than a RustCord does gets 429 for the rest of the
// minute (`limits` in `handle`; the numbers are in wrangler.example.toml).

const KEY = /^[0-9a-f]{64}$/;
export const MAX_LOOKUP = 50;
/**
 * Seconds between a RustCord's hellos (`every` in each answer). Cloudflare
 * counts every hello and lookup for the whole account, the website's requests
 * included: its free plan allows 100,000 a day, its paid one bills what goes
 * past 10 million a month. At an hour a RustCord open all day sends 24 hellos.
 */
export const HELLO_EVERY = 3600;
/** A row whose owner has said nothing for this long may be claimed by another secret. */
export const CLAIMABLE_AFTER = 30 * 86_400;
/** What `afterHello` and `afterBye` answer when the row is someone else's. */
export const FORBIDDEN = Symbol("forbidden");

/** What the service keeps of a secret: its SHA-256, in hex. */
export async function ownerOf(secret) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`rustcord-owner:${secret}`));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * A row after a hello from `owner` (null: no secret sent): the row to keep,
 * or FORBIDDEN.
 *
 * @typedef {{ joined: number, seen: number, hidden: boolean, owner: string | null }} Row
 * @param {Row | null} row
 * @param {string | null} owner
 * @param {number} now
 * @returns {Row | typeof FORBIDDEN}
 */
export function afterHello(row, owner, now) {
  const mine = row?.owner != null && row.owner === owner;
  if (mine) return { ...row, seen: now, hidden: false };
  // Someone else's: a shown badge can't be taken over, and a hidden one can't
  // be shown again. Unless its owner has said nothing for 30 days (a RustCord
  // reinstalled, or moved to another PC): the first secret since claims it.
  if (row?.owner != null && (owner == null || now - row.seen <= CLAIMABLE_AFTER)) return FORBIDDEN;
  // No row, or a hidden one that isn't yours: a new one, so its old date isn't shown.
  if (!row || row.hidden) return { joined: now, seen: now, hidden: false, owner };
  // Left behind, or nobody's yet (from before rows had owners): yours, with its date.
  return { ...row, seen: now, owner };
}

/**
 * A row after a bye from `owner`: the row to keep, null for no change, or
 * FORBIDDEN.
 *
 * @param {Row | null} row
 * @param {string | null} owner
 * @param {number} now
 * @returns {Row | null | typeof FORBIDDEN}
 */
export function afterBye(row, owner, now) {
  if (!row) return null;
  const mine = row.owner != null && row.owner === owner;
  // Yours, or nobody's yet: hidden, and the first secret claims it, so the
  // badge comes back with its date when that RustCord turns it on again. A
  // RustCord with the setting off says bye at every start, which keeps the row
  // its own; only the day is written down, not the time.
  if (mine || row.owner == null) return { ...row, seen: now - (now % 86_400), hidden: true, owner: row.owner ?? owner };
  // Someone else's: a hidden one answers as if there were no row; a shown one
  // (anyone can look it up anyway) says no.
  return row.hidden ? null : FORBIDDEN;
}

/**
 * Whose requests are counted together: an IPv4 address, or the first 48 bits
 * of an IPv6 one. (Any home line has billions of IPv6 addresses, so counting
 * each of them by itself would stop nobody.)
 *
 * @param {string} address
 */
export function networkOf(address) {
  if (!address.includes(":")) return address;
  const [first, last] = address.split("::").map((part) => (part ? part.split(":") : []));
  const between = Array(Math.max(0, 8 - first.length - (last?.length ?? 0))).fill("0");
  return [...first, ...between, ...(last ?? [])]
    .slice(0, 3)
    .map((group) => group.toLowerCase().replace(/^0+(?=.)/, ""))
    .join(":");
}

/**
 * What a sender may still ask for: false is one too many.
 *
 * @typedef {{ request(): Promise<boolean>, newRow(): Promise<boolean> }} Limits
 */

/** Nothing is counted (your own machine, the tests). @type {Limits} */
export const NO_LIMITS = { request: async () => true, newRow: async () => true };

function json(body, status = 200, more = {}) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...more },
  });
}

const tooMany = () => json({ error: "too many requests" }, 429, { "retry-after": "60" });

/**
 * @param {Request} request
 * @param {{ get(key: string): Promise<Row | null>, put(key: string, row: Row): Promise<void>, lookup(keys: string[]): Promise<Record<string, [number, number]>> }} store
 * @param {number} now Unix seconds.
 * @param {Limits} limits
 */
export async function handle(request, store, now = Math.floor(Date.now() / 1000), limits = NO_LIMITS) {
  const { pathname } = new URL(request.url);
  if (request.method !== "POST" || !["/v1/hello", "/v1/bye", "/v1/lookup"].includes(pathname)) {
    return json({ error: "not found" }, 404);
  }
  // A web page can make its visitors' browsers send text/plain POSTs to any
  // site without asking first; application/json needs a preflight, which this
  // service never answers, so browsers can't be used to write rows.
  const type = (request.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase();
  if (type !== "application/json") return json({ error: "send application/json" }, 415);
  // (Before anything is read, so a flood costs as little as it can.)
  if (!(await limits.request())) return tooMany();
  // 50 keys and their JSON wrapping: anything much longer isn't one of ours.
  const text = await request.text();
  if (text.length > 4096) return json({ error: "too long" }, 413);
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    return json({ error: "not JSON" }, 400);
  }
  if (pathname === "/v1/lookup") {
    const keys = body?.keys;
    if (!Array.isArray(keys) || keys.length > MAX_LOOKUP || !keys.every((k) => typeof k === "string" && KEY.test(k))) {
      return json({ error: "bad keys" }, 400);
    }
    return json({ now, every: HELLO_EVERY, users: keys.length ? await store.lookup([...new Set(keys)]) : {} });
  }
  const key = body?.key;
  if (typeof key !== "string" || !KEY.test(key)) return json({ error: "bad key" }, 400);
  const secret = body?.secret;
  if (secret !== undefined && (typeof secret !== "string" || !KEY.test(secret))) return json({ error: "bad secret" }, 400);
  const owner = secret === undefined ? null : await ownerOf(secret);
  const row = await store.get(key);
  const next = pathname === "/v1/hello" ? afterHello(row, owner, now) : afterBye(row, owner, now);
  if (next === FORBIDDEN) return json({ error: "this row belongs to another RustCord" }, 403);
  // Rows that are new or change hands are counted once more, by themselves:
  // nobody can fill the table, and everyone who has a row keeps it meanwhile.
  if (next && next.owner !== row?.owner && !(await limits.newRow())) return tooMany();
  if (next) await store.put(key, next);
  // No change (a bye for a row that isn't there or is hidden) answers like a
  // lookup would: nothing.
  return json({ now, every: HELLO_EVERY, users: next && !next.hidden ? { [key]: [next.joined, next.seen] } : {} });
}

/** Rows in memory (the local server and the tests). */
export function memoryStore(rows = new Map()) {
  return {
    rows,
    async get(key) {
      const row = rows.get(key);
      return row ? { ...row } : null;
    },
    async put(key, row) {
      rows.set(key, { ...row });
    },
    async lookup(keys) {
      const users = {};
      for (const key of keys) {
        const row = rows.get(key);
        if (row && !row.hidden) users[key] = [row.joined, row.seen];
      }
      return users;
    },
  };
}
