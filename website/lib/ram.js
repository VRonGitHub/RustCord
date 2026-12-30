// The RAM leaderboard: who runs RustCord with the least memory (Settings → RAM Leaderboard).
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
// RustCord reports every few hours; more often changes nothing.
const REPORT_SECONDS = 50 * 60;
const DAY = 24 * 60 * 60;
// After this long without a report somebody leaves the list, and later the database.
const SHOWN = 14 * DAY;
const KEPT = 30 * DAY;
// Everybody on the list shows a picture and a name to everybody, so an account made for that alone
// can't be on it.
const OLD_ENOUGH = 30 * DAY;
// How long a name and a picture are good before Discord is asked again.
const CHECKED = 7 * DAY;
// Averages from here on count in the list (in MB). A lower one is listed apart: Windows can take
// nearly all of a program's memory back while it does nothing.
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

/** Notes somebody's average; false if they aren't on the list (any more), null if it can't be one. */
export async function report(env, { secret, mb }, now) {
  const rounded = typeof mb === "number" ? Math.round(mb * 10) / 10 : 0;
  if (!(rounded > 0 && rounded <= MOST)) return null;
  if (!matches(secret, SECRET)) return false;
  const row = await env.DB.prepare("SELECT discord, system, reported, checked FROM ram WHERE secret = ?").bind(await hash(secret)).first();
  if (!row) return false;
  if (row.reported && now - row.reported < REPORT_SECONDS) return true;
  await env.DB.prepare("UPDATE ram SET mb = ?, reported = ? WHERE discord = ? AND system = ?").bind(rounded, now, row.discord, row.system).run();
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
const empty = (now) => ({ made: now, ...Object.fromEntries(SYSTEMS.map((system) => [system, { ...nobody(), low: nobody() }])) });

/**
 * The best of each system with when their average came, and for everybody else's place how many
 * people use each whole number of megabytes. Who is below LEAST comes apart (`low`): RustCord puts
 * the two together for "Any number", and older versions never read it. The answer is kept, so that a
 * look at the list reads one row and not all of them.
 */
async function make(env, now) {
  const counted = "mb IS NOT NULL AND reported > ? AND discord NOT IN (SELECT discord FROM ram_hidden)";
  const [, top, all] = await env.DB.batch([
    env.DB.prepare("DELETE FROM ram WHERE COALESCE(reported, joined) < ?").bind(now - KEPT),
    env.DB.prepare(
      `SELECT * FROM (SELECT discord, system, name, picture, mb, reported, ROW_NUMBER() OVER (PARTITION BY system, mb < ${LEAST} ORDER BY mb, reported) AS place FROM ram WHERE ${counted})
       WHERE place <= CASE WHEN mb < ${LEAST} THEN ${TOP_LOW} ELSE ${TOP} END ORDER BY place`,
    ).bind(now - SHOWN),
    env.DB.prepare(`SELECT system, CAST(mb AS INTEGER) AS whole, COUNT(*) AS people FROM ram WHERE ${counted} GROUP BY system, whole ORDER BY whole`).bind(now - SHOWN),
  ]);
  const part = (system, belongs) => {
    const marks = all.results.filter((row) => row.system === system && belongs(row.whole)).map(({ whole, people }) => [whole, people]);
    const rows = top.results.filter((row) => row.system === system && belongs(row.mb));
    return {
      people: marks.reduce((sum, [, people]) => sum + people, 0),
      top: rows.map(({ discord: id, name, picture, mb, reported: at }) => ({ id, name, picture, mb, at })),
      marks,
    };
  };
  const body = empty(now);
  for (const system of SYSTEMS) body[system] = { ...part(system, (mb) => mb >= LEAST), low: part(system, (mb) => mb < LEAST) };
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
