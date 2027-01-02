// node --no-warnings website/lib/ram.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { onRequestGet, onRequestPost } from "../functions/api/ram/index.js";
import { onRequestPost as joins } from "../functions/api/ram/join.js";
import { onRequestPost as leaves } from "../functions/api/ram/leave.js";

// Cloudflare's D1 on Node's own SQLite, as far as lib/ram.js uses it.
const db = new DatabaseSync(":memory:");
db.exec(readFileSync(new URL("../schema.sql", import.meta.url), "utf8"));
const statement = (sql, values) => ({
  bind: (...bound) => statement(sql, bound),
  first: async () => sql.get(...values) ?? null,
  run: async () => ({ meta: { changes: Number(sql.run(...values).changes) } }),
  all: async () => ({ results: sql.all(...values) }),
});
const DB = { prepare: (sql) => statement(db.prepare(sql), []), batch: (list) => Promise.all(list.map((one) => one.all())) };
const env = { DB, DISCORD_ID: "1", DISCORD_SECRET: "s", DISCORD_TOKEN: "bot" };

// Discord: a code belongs to the account it names.
const people = {};
const asked = [];
globalThis.fetch = async (url, options = {}) => {
  const what = `${options.method} ${String(url).slice("https://discord.com/api/v10".length)}`;
  asked.push(what);
  if (what === "POST /oauth2/token") {
    const code = options.body.get("code");
    return people[code] ? Response.json({ access_token: code }) : Response.json({ error: "invalid_grant" }, { status: 400 });
  }
  if (what === "GET /users/@me") return Response.json(people[options.headers.Authorization.slice("Bearer ".length)]);
  if (what === "POST /oauth2/token/revoke") return Response.json({});
  const [, id] = /^GET \/users\/(\d+)$/.exec(what) ?? [];
  const found = Object.values(people).find((user) => user.id === id);
  if (found && options.headers.Authorization === "Bot bot") return Response.json(found);
  return Response.json({ message: "Unknown User" }, { status: 404 });
};
console.log = () => {};
let edge = new Map();
globalThis.caches = { default: { match: async (key) => edge.get(key)?.clone(), put: async (key, answer) => void edge.set(key, answer) } };
let now = 1_798_600_000;
Date.now = () => now * 1000;

const post = async (to, body, headers = {}) => {
  const text = typeof body === "string" ? body : JSON.stringify(body);
  const request = new Request("https://x/api/ram", { method: "POST", body: text, headers: { "Content-Type": "application/json", "Content-Length": String(text.length), ...headers } });
  return (await to({ env, request })).status;
};
const seen = async () => {
  edge = new Map();
  const answer = await onRequestGet({ env, request: new Request("https://x/api/ram?again=1"), waitUntil: () => {} });
  assert.equal(answer.status, 200);
  return answer.json();
};
const secret = (n) => String(n).padStart(64, "0");
const person = (n, more = {}) => (people[`code-number-${n}`] = { id: String(100000000000000000n + BigInt(n)), username: `user${n}`, global_name: `User ${n}`, avatar: "0123456789abcdef0123456789abcdef", ...more });
const add = (n, system = "windows") => post(joins, { code: `code-number-${n}`, secret: secret(n), system });
const tell = (n, mb, low) => post(onRequestPost, { secret: secret(n), mb, low });
const names = (list) => list.top.map((row) => row.name);

const none = { people: 0, top: [], marks: [] };
const nobody = { ...none, low: { ...none, also: [] } };
assert.deepEqual(await seen(), { made: now, windows: nobody, macos: nobody, linux: nobody });

// Only whom Discord confirms, and their permission goes back at once.
person(1);
assert.equal(await post(joins, { code: "code-from-nowhere", secret: secret(1), system: "windows" }), 503);
assert.equal(await tell(1, 60), 404, "nobody yet");
assert.equal(await add(1), 204);
assert.deepEqual(asked.slice(-3), ["POST /oauth2/token", "GET /users/@me", "POST /oauth2/token/revoke"]);
assert.ok(!JSON.stringify(db.prepare("SELECT * FROM ram").all()).includes(secret(1)), "the secret itself isn't kept");
now += 601;
assert.deepEqual((await seen()).windows, nobody, "not before the first number");

// The least first; the list is made again every ten minutes.
for (const [n, mb, system] of [[2, 48.26, "windows"], [3, 71, "windows"], [4, 90, "linux"], [5, 48.9, "windows"]]) {
  person(n);
  assert.equal(await add(n, system), 204);
  assert.equal(await tell(n, mb), 204);
}
assert.equal(await tell(1, 60.04), 204);
assert.deepEqual((await seen()).windows, nobody);
const at = now;
now += 601;
const first = await seen();
assert.deepEqual(first.windows, {
  people: 4,
  top: [
    { id: "100000000000000002", name: "User 2", picture: "0123456789abcdef0123456789abcdef", mb: 48.3, at },
    { id: "100000000000000005", name: "User 5", picture: "0123456789abcdef0123456789abcdef", mb: 48.9, at },
    { id: "100000000000000001", name: "User 1", picture: "0123456789abcdef0123456789abcdef", mb: 60, at },
    { id: "100000000000000003", name: "User 3", picture: "0123456789abcdef0123456789abcdef", mb: 71, at },
  ],
  marks: [[48, 2], [60, 1], [71, 1]],
  low: { ...none, also: [] },
});
assert.deepEqual([names(first.linux), first.macos], [["User 4"], nobody]);

// A new record counts ten minutes after the last report. One that comes sooner is turned away, so
// that RustCord sends it again. Any other number changes nothing for an hour.
const reported = () => db.prepare("SELECT reported FROM ram WHERE name = 'User 1'").get().reported;
assert.equal(await tell(1, 61), 204);
assert.equal(reported(), at);
assert.equal(await tell(1, 48.5), 204);
assert.equal(reported(), now);
now += 539;
assert.equal(await tell(1, 20), 429);
assert.equal(await tell(1, 20, 5), 429);
assert.equal(await tell(1, 48.5), 204);
assert.equal(reported(), now - 539);
now += 62;
assert.deepEqual((await seen()).windows.top.map((row) => [row.name, row.mb]), [["User 2", 48.3], ["User 1", 48.5], ["User 5", 48.9], ["User 3", 71]]);
assert.equal(await tell(1, 30), 204);
now += 601;
assert.deepEqual(names((await seen()).windows), ["User 1", "User 2", "User 5", "User 3"]);

// The list has records: more memory later doesn't change one, nor does the same number again.
const record = async (n) => {
  const { windows } = await seen();
  const of = (list) => list.top.filter((row) => row.name === `User ${n}`).map((row) => [row.mb, row.at]);
  return [of(windows), of(windows.low)];
};
const set = now - 601;
for (const mb of [300, 30, 30.04, 95.5]) {
  now += 3601;
  assert.equal(await tell(1, mb), 204);
  now += 601;
  assert.deepEqual(await record(1), [[[30, set]], []], String(mb));
}
// Two reports at the same moment, `other` coming in while `mb` is being kept: only that one counts.
// The other doesn't undo it, and a record isn't lost that way.
const during = async (mb, other) => {
  const { prepare } = DB;
  let through;
  DB.prepare = (sql) => {
    const made = prepare(sql);
    if (!sql.startsWith("UPDATE ram SET mb")) return made;
    DB.prepare = prepare;
    return { bind: (...values) => ({ run: async () => ((through = await tell(1, other)), made.bind(...values).run()) }) };
  };
  return [await tell(1, mb), through];
};
now += 3601;
assert.deepEqual(await during(29.9, 88), [429, 204]);
now += 3601;
assert.deepEqual(await record(1), [[[30, set]], []]);
assert.deepEqual(await during(88, 29.9), [204, 204]);
now += 601;
assert.deepEqual(await record(1), [[[29.9, now - 601]], []]);

// Nothing but what RustCord sends.
for (const mb of [0, 0.04, 100001, -1, "60", null, undefined, [60], {}, true]) assert.equal(await tell(1, mb), 400, String(mb));
for (const low of [0, -1, "9", null, 100001, [9]]) assert.equal(await tell(1, 60, low), 400, String(low));
assert.equal(await post(onRequestPost, '{"secret":"' + secret(1) + '","mb":1e999}'), 400);
for (const wrong of ["", "x".repeat(64), "A".repeat(64), secret(1) + "0", 5, null, { a: 1 }, [secret(1)]]) {
  assert.equal(await post(onRequestPost, { secret: wrong, mb: 60 }), 404);
  assert.equal(await post(leaves, { secret: wrong }), 404);
  assert.equal(await post(joins, { code: "code-number-1", secret: wrong, system: "windows" }), 404);
}
for (const system of ["", "Windows", "dos", 5, null, ["windows"], "__proto__"]) assert.equal(await post(joins, { code: "code-number-1", secret: secret(1), system }), 404);
for (const code of ["", "short", "a b c d e f g h", "<script>alert(1)</script>", 5, null, ["code-number-1"], "x".repeat(201)]) assert.equal(await post(joins, { code, secret: secret(1), system: "windows" }), 404);
for (const body of ["", "[]", "null", "5", "{", `"${"x".repeat(20)}"`]) assert.equal(await post(onRequestPost, body), 400, body);
assert.equal(await post(onRequestPost, { secret: secret(1), mb: 60, more: "x".repeat(1000) }), 400, "too long");
assert.equal(await post(onRequestPost, { secret: secret(1), mb: 60 }, { "Content-Type": "text/plain" }), 400, "from a web page");
assert.equal(await post(onRequestPost, { secret: secret(1), mb: 60 }, { "Content-Type": "application/x-www-form-urlencoded" }), 400);

// Names and pictures that aren't just that.
const BAD = "\u202Egnp.exe\u0000 <img src=x onerror=alert(1)>\n\u200B" + "a\u0301\u0301\u0301\u0301\u0301" + "b".repeat(60);
person(6, { global_name: BAD, avatar: "../../../evil.png?" });
person(7, { global_name: "free nitro at evil.gg", avatar: "a_0123456789abcdef0123456789abcdef" });
person(8, { global_name: null, avatar: null });
person(9, { id: "1'; DROP TABLE ram; --" });
for (const [n, mb] of [[6, 10], [7, 11], [8, 12]]) {
  assert.equal(await add(n), 204);
  assert.equal(await tell(n, mb), 204);
}
assert.equal(await add(9), 404);
// (An account made a week ago.)
person(10, { id: String(BigInt((now - 7 * 24 * 3600) * 1000 - 1_420_070_400_000) << 22n) });
assert.equal(await add(10), 403);
now += 601;
const [six, seven, eight] = (await seen()).windows.top;
assert.match(six.name, /^gnp\.exe <img src=x onerror=/, "plain text, which RustCord paints as such");
assert.ok([...six.name].length <= 32 && !/[\p{C}\n]/u.test(six.name) && six.picture === null);
assert.deepEqual([seven.name, seven.picture], ["", "a_0123456789abcdef0123456789abcdef"]);
assert.deepEqual([eight.name, eight.picture], ["user8", null]);

// Below 10 MB: listed apart, where older versions of RustCord don't look.
person(14);
assert.equal(await add(14), 204);
assert.equal(await tell(14, 9.94), 204);
person(15);
assert.equal(await add(15), 204);
assert.equal(await tell(15, 9.96), 204, "10 MB, rounded as it is shown");
person(16);
assert.equal(await add(16), 204);
assert.equal(await tell(16, 3.2), 204);
now += 601;
const low = (await seen()).windows;
assert.deepEqual([names(low.low), low.low.top.map((row) => row.mb), low.low.people, low.low.marks], [["User 16", "User 14"], [3.2, 9.9], 2, [[3, 1], [9, 1]]]);
assert.ok(low.top.every((row) => row.mb >= 10) && names(low).includes("User 15") && low.marks.every(([mb]) => mb >= 10));
assert.equal(low.people, low.top.length);

// One of each: they stay on the usual list with their record there, and RustCord is told that they
// are on both. It can send the two at once.
const day = now - 601;
now += 3601;
assert.equal(await tell(14, 55), 204);
assert.equal(await tell(15, 12, 8), 204);
now += 601;
const twice = (await seen()).windows;
assert.deepEqual(await record(14), [[[55, now - 601]], [[9.9, day]]]);
assert.deepEqual(await record(15), [[[10, day]], [[8, now - 601]]], "10 MB was the lower one from there on");
assert.deepEqual([twice.low.people, twice.low.also], [3, [[10, 1], [55, 1]]]);
assert.equal(twice.people, low.people + 1);
for (const n of [14, 15, 16]) assert.equal(await post(leaves, { secret: secret(n) }), 204);

// Rows from before records were kept: their last average, whichever list it is for, with the date
// of the last report.
for (const [n, mb] of [[17, 44], [18, 6.5]]) {
  person(n);
  assert.equal(await add(n), 204);
  assert.equal(await tell(n, 70), 204);
  db.prepare("UPDATE ram SET mb = ?, recorded = NULL, low = NULL, low_at = NULL WHERE name = ?").run(mb, `User ${n}`);
}
const old = now;
now += 601;
assert.deepEqual([await record(17), await record(18)], [[[[44, old]], []], [[], [[6.5, old]]]]);
now += 3601;
assert.equal(await tell(17, 61), 204);
assert.equal(await tell(18, 61), 204);
now += 601;
assert.deepEqual([await record(17), await record(18)], [[[[44, old]], []], [[[61, now - 601]], [[6.5, old]]]]);
for (const n of [17, 18]) assert.equal(await post(leaves, { secret: secret(n) }), 204);

// Another computer takes the place over; another system has its own.
assert.equal(await post(joins, { code: "code-number-2", secret: secret(22), system: "windows" }), 204);
assert.equal(await tell(2, 40), 404, "the first computer");
assert.equal(await post(joins, { code: "code-number-2", secret: secret(23), system: "macos" }), 204);
now += 3601;
assert.equal(await tell(22, 40), 204);
assert.equal(await tell(23, 200), 204);
now += 601;
const both = await seen();
assert.deepEqual([both.windows.top.find((row) => row.name === "User 2").mb, names(both.macos)], [40, ["User 2"]]);

// Taken off by the team: joining again doesn't help.
db.exec("INSERT INTO ram_hidden VALUES ('100000000000000002')");
assert.equal(await post(joins, { code: "code-number-2", secret: secret(22), system: "windows" }), 204);
now += 601;
const without = await seen();
assert.deepEqual([names(without.windows).includes("User 2"), without.macos], [false, nobody]);

// A name is looked up again after a week, when a report comes in; without an answer the old one stays.
person(1, { global_name: "New name", avatar: null });
person(3, { id: "100000000000009999" });
now += 8 * 24 * 3600;
assert.equal(await tell(1, 29), 204);
assert.equal(await tell(3, 70), 204);
now += 601;
const renamed = (await seen()).windows.top;
assert.deepEqual(renamed.find((row) => row.mb === 29), { id: "100000000000000001", name: "New name", picture: null, mb: 29, at: now - 601 });
assert.equal(renamed.find((row) => row.mb === 70).name, "User 3");

// Leaving is at once, and only one's own place.
assert.equal(await post(leaves, { secret: secret(1) }), 204);
assert.ok(!JSON.stringify(await seen()).includes("New name"));
assert.equal(await tell(1, 31), 404);
assert.equal(await post(leaves, { secret: secret(1) }), 404, "nothing left to do");

// Somebody leaves while the list is being made: it isn't kept with them on it.
person(11);
assert.equal(await add(11), 204);
assert.equal(await tell(11, 12.5), 204);
now += 601;
const batch = DB.batch;
DB.batch = async (all) => {
  const results = await batch(all);
  DB.batch = batch;
  assert.equal(await post(leaves, { secret: secret(11) }), 204);
  return results;
};
await seen();
assert.ok(!JSON.stringify(await seen()).includes("User 11"));

// On two computers in turn, only the second one's place is there to leave.
person(12);
assert.equal(await post(joins, { code: "code-number-12", secret: secret(120), system: "windows" }), 204);
assert.equal(await post(joins, { code: "code-number-12", secret: secret(121), system: "windows" }), 204);
assert.equal(await post(leaves, { secret: secret(120) }), 404);
assert.equal(await post(leaves, { secret: secret(121) }), 204);

// Joined and never heard of again: another system's reports don't keep that.
person(13);
assert.equal(await add(13, "linux"), 204);
assert.equal(await post(joins, { code: "code-number-13", secret: secret(130), system: "macos" }), 204);
for (let week = 0; week < 5; week++) {
  assert.equal(await tell(130, 80), 204);
  now += 7 * 24 * 3600 + 1;
}
await seen();
assert.deepEqual(db.prepare("SELECT system FROM ram WHERE name = 'User 13'").all().map((row) => row.system), ["macos"]);

// Two weeks without a report: off the list. A month: gone.
now += 14 * 24 * 3600 + 601;
assert.deepEqual((await seen()).windows, nobody);
assert.ok(db.prepare("SELECT COUNT(*) AS n FROM ram").get().n > 0);
now += 17 * 24 * 3600;
await seen();
assert.equal(db.prepare("SELECT COUNT(*) AS n FROM ram").get().n, 0);

// A hundred at most, and everybody's place can still be told.
for (let n = 1000; n < 1130; n++) {
  person(n);
  assert.equal(await add(n), 204);
  assert.equal(await tell(n, n / 10), 204);
}
now += 601;
const { windows } = await seen();
assert.deepEqual([windows.people, windows.top.length, windows.marks.reduce((sum, [, n]) => sum + n, 0)], [130, 100, 130]);
assert.ok(JSON.stringify(await seen()).length < 32 * 1024, "well under what RustCord reads");

// Kept at the edge in between, and without a database nothing breaks.
const again = await onRequestGet({ env, request: new Request("https://x/api/ram"), waitUntil: () => {} });
assert.equal(again.headers.get("Cache-Control"), "public, max-age=300");
edge = new Map();
assert.equal((await onRequestGet({ env: {}, request: new Request("https://x/api/ram"), waitUntil: () => {} })).status, 503);
assert.equal((await joins({ env: {}, request: new Request("https://x/", { method: "POST" }) })).status, 503);
process.stdout.write("ram: ok\n");
