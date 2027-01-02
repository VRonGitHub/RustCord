// The RAM leaderboard: who runs RustCord with the least memory (Settings → RAM Leaderboard).
//
// It lists records: the lowest average somebody's RustCord ever reported. A higher one that comes
// later only says that they are still there.
//
// Only people who join it in RustCord are on it. Discord confirms their account once, and their
// name and picture come from Discord too, never from them. After that their RustCord sends one
// number now and then. So nothing somebody typed or picked ever comes in here, and what goes out
// can hold nothing else: an ID, a picture's hash and a number each have to look exactly like one.
import { account, handBack, identity } from "./discord.js";
import { shownName } from "./donations.js";

const SYSTEMS = ["windows", "macos", "linux"];
const TOP = 100;
// Of those below LEAST: with more, the answer could be too long for RustCords from before them.
const TOP_LOW = 50;
// The list is made at most this often, however many people look at it.
const LIST_SECONDS = 10 * 60;
// RustCord reports every few hours; more often changes nothing, except for a new record, which
// counts sooner.
const REPORT_SECONDS = 50 * 60;
const RECORD_SECONDS = 9 * 60;
const DAY = 24 * 60 * 60;
// After this long without a report somebody leaves the list, and later the database.
const SHOWN = 14 * DAY;
const KEPT = 30 * DAY;
// Everybody on the list shows a picture and a name to everybody, so an account made for that alone
// can't be on it.
const OLD_ENOUGH = 30 * DAY;
// How long a name and a picture are good before Discord is asked again.
const CHECKED = 7 * DAY;
// Averages from here on count in the list (in MB). Lower ones are listed apart: Windows can take
// nearly all of a program's memory back while it does nothing. So everybody can have two records,
// and one low average doesn't take anybody off the usual list.
const LEAST = 10;
const MOST = 100_000;
// More than RustCord ever posts.
const LONGEST = 1024;

/** Whether the site has all it needs. */
export const ready = (env) => Boolean(env.DB && env.DISCORD_ID && env.DISCORD_SECRET);

/**
 * What a RustCord posted; null for anything else. A web page can't post this type to another site
 * without that site's permission, and this one gives none.
 */
export async function posted(request) {
  const length = Number(request.headers.get("Content-Length") || NaN);
  if (request.headers.get("Content-Type") !== "application/json" || !(length <= LONGEST)) return null;
  const body = await request.json().catch(() => null);
  return body && typeof body === "object" && !Array.isArray(body) ? body : null;
}

const matches = (value, pattern) => typeof value === "string" && pattern.test(value);
const SECRET = /^[0-9a-f]{64}$/;

/** Puts the account Discord confirmed on the list; false if anything about it is wrong, "young" if it is too new. */
export async function join(env, { code, secret, system }, now) {
  if (!matches(code, /^[\w-]{10,200}$/) || !matches(secret, SECRET) || !SYSTEMS.includes(system)) return false;
  const { token, user } = await identity(env, code);
  await handBack(env, token);
  if (!matches(user.id, /^\d{15,20}$/)) return false;
  if (now - made(user.id) < OLD_ENOUGH) return "young";
  const { name, picture } = shown(user);
  // Another computer with the same system takes over the place there is.
  await env.DB.prepare(
    `INSERT INTO ram (discord, system, name, picture, secret, joined, checked) VALUES (?, ?, ?, ?, ?, ?, ?)
     ON CONFLICT (discord, system) DO UPDATE SET name = excluded.name, picture = excluded.picture, secret = excluded.secret, joined = excluded.joined, checked = excluded.checked`,
  )
    .bind(user.id, system, name, picture, await hash(secret), now, now)
    .run();
  return true;
}

/**
 * Notes somebody's average, or both of their records (`low`: the one below LEAST); false if they
 * aren't on the list (any more), null if it can't be one, "early" for a new record that came too
 * soon after the last report.
 */
export async function report(env, { secret, mb, low }, now) {
  const sent = (low === undefined ? [mb] : [mb, low]).map(average);
  if (sent.includes(null)) return null;
  if (!matches(secret, SECRET)) return false;
  const whose = await hash(secret);
  const row = await env.DB.prepare("SELECT discord, system, mb, recorded, low, low_at, reported, checked FROM ram WHERE secret = ?").bind(whose).first();
  if (!row) return false;
  const [usual, below] = records(row, sent, now);
  const better = usual.mb !== row.mb || below.mb !== row.low;
  // (A record that doesn't count is sent again later, if RustCord knows that.)
  const tooSoon = better ? "early" : true;
  if (row.reported && now - row.reported < (better ? RECORD_SECONDS : REPORT_SECONDS)) return tooSoon;
  // (Of two at the same moment only the first counts, as when the second comes a little later.)
  const { meta } = await env.DB.prepare("UPDATE ram SET mb = ?, recorded = ?, low = ?, low_at = ?, reported = ? WHERE secret = ? AND reported IS ?")
    .bind(usual.mb, usual.at, below.mb, below.at, now, whose, row.reported)
    .run();
  if (!meta.changes) return tooSoon;
  if (now - row.checked >= CHECKED && env.DISCORD_TOKEN) {
    // (Where Discord doesn't answer, the old ones stay for another week.)
    const user = await account(env, row.discord).catch((error) => console.log(`ram: ${error.message}`));
    const { name, picture } = user ? shown(user) : {};
    await (user
      ? env.DB.prepare("UPDATE ram SET name = ?, picture = ?, checked = ? WHERE discord = ?").bind(name, picture, now, row.discord)
      : env.DB.prepare("UPDATE ram SET checked = ? WHERE discord = ?").bind(now, row.discord)
    ).run();
  }
  return true;
}

// An average as it is kept, to a tenth of a megabyte; null for what can't be one.
const average = (mb) => {
  const rounded = typeof mb === "number" ? Math.round(mb * 10) / 10 : 0;
  return rounded > 0 && rounded <= MOST ? rounded : null;
};

/**
 * Somebody's two records once `sent` came in: their lowest average from LEAST on, and their lowest
 * below it. A number reached again keeps its first date. (Rows from before records were kept have
 * their last average in `mb`, high or low, and no date for it. The last of them go in January 2027.)
 */
function records(row, sent, now) {
  const all = [{ mb: row.mb, at: row.recorded ?? row.reported }, { mb: row.low, at: row.low_at }, ...sent.map((mb) => ({ mb, at: now }))].filter((one) => one.mb !== null);
  const lowest = (some) => some.reduce((best, one) => (best.mb === null || one.mb < best.mb ? one : best), { mb: null, at: null });
  return [lowest(all.filter((one) => one.mb >= LEAST)), lowest(all.filter((one) => one.mb < LEAST))];
}

/** Forgets somebody, at once; false if there is nobody to forget. */
export async function leave(env, { secret }) {
  if (!matches(secret, SECRET)) return false;
  const { meta } = await env.DB.prepare("DELETE FROM ram WHERE secret = ?").bind(await hash(secret)).run();
  if (!meta.changes) return false;
  // Whoever looks next makes the list anew, and one that is being made right now isn't kept.
  await env.DB.prepare("UPDATE ram_list SET made = 0").run();
  return true;
}

/** The list everybody gets. */
export async function list(env, now) {
  const kept = await env.DB.prepare("SELECT made, body FROM ram_list WHERE id = 1").first();
  if (!kept) {
    await env.DB.prepare("INSERT INTO ram_list (id, made, body) VALUES (1, ?, ?) ON CONFLICT DO NOTHING").bind(now, JSON.stringify(empty(now))).run();
  } else {
    if (now - kept.made < LIST_SECONDS) return JSON.parse(kept.body);
    // One request makes the new one; the others go on with this one meanwhile.
    const { meta } = await env.DB.prepare("UPDATE ram_list SET made = ? WHERE id = 1 AND made = ?").bind(now, kept.made).run();
    if (!meta.changes) return JSON.parse(kept.body);
  }
  const body = await make(env, now);
  await env.DB.prepare("UPDATE ram_list SET body = ? WHERE id = 1 AND made = ?").bind(JSON.stringify(body), now).run();
  return body;
}

const nobody = () => ({ people: 0, top: [], marks: [] });
const empty = (now) => ({ made: now, ...Object.fromEntries(SYSTEMS.map((system) => [system, { ...nobody(), low: { ...nobody(), also: [] } }])) });

/**
 * The best of each system with when their record was set, and for everybody else's place how many
 * people have each whole number of megabytes. Records below LEAST come apart (`low`): RustCord puts
 * the two together for "Any number". Who has one of each is in both lists; `also` says where in the
 * usual one, so that RustCord counts them once. The answer is kept, so that a look at the list reads
 * one row and not all of them.
 */
async function make(env, now) {
  const counted = "reported > ?1 AND discord NOT IN (SELECT discord FROM ram_hidden)";
  const both = `(SELECT discord, system, name, picture, mb, COALESCE(recorded, reported) AS at FROM ram WHERE mb IS NOT NULL AND ${counted}
    UNION ALL SELECT discord, system, name, picture, low, low_at FROM ram WHERE low IS NOT NULL AND ${counted})`;
  const marked = (from) => env.DB.prepare(`SELECT system, CAST(mb AS INTEGER) AS whole, COUNT(*) AS people FROM ${from} GROUP BY system, whole ORDER BY whole`).bind(now - SHOWN);
  const [, top, all, twice] = await env.DB.batch([
    env.DB.prepare("DELETE FROM ram WHERE COALESCE(reported, joined) < ?").bind(now - KEPT),
    env.DB.prepare(
      `SELECT * FROM (SELECT *, ROW_NUMBER() OVER (PARTITION BY system, mb < ${LEAST} ORDER BY mb, at) AS place FROM ${both})
       WHERE place <= CASE WHEN mb < ${LEAST} THEN ${TOP_LOW} ELSE ${TOP} END ORDER BY place`,
    ).bind(now - SHOWN),
    marked(both),
    marked(`ram WHERE mb IS NOT NULL AND low IS NOT NULL AND ${counted}`),
  ]);
  const marks = (rows, system, belongs) => rows.results.filter((row) => row.system === system && belongs(row.whole)).map(({ whole, people }) => [whole, people]);
  const part = (system, belongs) => {
    const own = marks(all, system, belongs);
    const rows = top.results.filter((row) => row.system === system && belongs(row.mb));
    return {
      people: own.reduce((sum, [, people]) => sum + people, 0),
      top: rows.map(({ discord: id, name, picture, mb, at }) => ({ id, name, picture, mb, at })),
      marks: own,
    };
  };
  const body = empty(now);
  for (const system of SYSTEMS) body[system] = { ...part(system, (mb) => mb >= LEAST), low: { ...part(system, (mb) => mb < LEAST), also: marks(twice, system, () => true) } };
  return body;
}

// When an account was made: its ID says so.
const made = (id) => Number((BigInt(id) >> 22n) + 1_420_070_400_000n) / 1000;

// A name that is an address or an advert stays empty, and RustCord shows none.
const shown = (user) => ({
  name: shownName(user.global_name || user.username) ?? "",
  picture: matches(user.avatar, /^(a_)?[0-9a-f]{32}$/) ? user.avatar : null,
});

async function hash(secret) {
  const bytes = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(secret)));
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}
