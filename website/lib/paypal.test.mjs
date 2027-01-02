// node --no-warnings website/lib/paypal.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { onRequestGet as answered } from "../functions/api/discord/callback.js";
import { onRequestGet as asks } from "../functions/api/discord/connect.js";
import { onRequestGet as donationsNow } from "../functions/api/donations.js";
import { onRequestPost } from "../functions/api/paypal/[key].js";
import { onRequestGet } from "../functions/api/paypal/index.js";
import { publicParts, withPayPal } from "./paypal.js";

const KEY = "the-key";
const RATES = `<Cube time='2026-12-24'><Cube currency='USD' rate='1.2'/><Cube currency='GBP' rate='0.8'/><Cube currency='JPY' rate='180'/></Cube>`;

// Cloudflare's D1 on Node's own SQLite, as far as lib/paypal.js uses it.
function database() {
  const db = new DatabaseSync(":memory:");
  db.exec(readFileSync(new URL("../schema.sql", import.meta.url), "utf8"));
  return { prepare: (sql) => statement(db.prepare(sql), []) };
}
const statement = (sql, values) => ({
  bind: (...bound) => statement(sql, bound),
  first: async () => sql.get(...values) ?? null,
  run: async () => sql.run(...values),
  all: async () => ({ results: sql.all(...values) }),
});

// PayPal, the exchange rates, Discord and Buy Me a Coffee.
let paypalSays = "VERIFIED";
let ratesWork = true;
let asked = [];
let discord = {};
globalThis.fetch = async (url, options = {}) => {
  asked.push([String(url), options.body]);
  if (String(url).startsWith("https://ipnpb.paypal.com/")) return new Response(paypalSays);
  if (String(url).startsWith("https://www.ecb.europa.eu/")) return ratesWork ? new Response(RATES) : new Response("", { status: 503 });
  if (String(url).startsWith("https://discord.com/api/v10/")) {
    const [status, answer] = discord[`${options.method} ${String(url).slice(27)}`] ?? [404, { code: 10007 }];
    return new Response(status === 204 ? null : JSON.stringify(answer), { status });
  }
  throw new Error("no answer");
};
console.log = () => {};

const env = { DB: database(), PAYPAL_KEY: KEY };
const send = async (fields, key = KEY) => {
  const body = typeof fields === "string" ? fields : new URLSearchParams(fields).toString();
  const request = new Request(`https://x/api/paypal/${key}`, { method: "POST", body });
  return (await onRequestPost({ env, params: { key }, request })).status;
};
// What the site was last built with.
let built = null;
const ASSETS = { fetch: async () => (built ? Response.json(built) : new Response("", { status: 404 })) };
const shown = async () => (await onRequestGet({ env: { ...env, ASSETS }, request: new Request("https://x/api/paypal") })).json();
const counted = async () => {
  const { top, names, ...sums } = await shown();
  return sums;
};
const donation = (id, amount, currency = "USD", more = {}) => ({
  txn_type: "web_accept", payment_status: "Completed", txn_id: id, mc_gross: amount, mc_currency: currency, receiver_id: "MINE", first_name: "Jo", payer_email: "jo@example.com", ...more,
});
const later = (id, parent, status, amount, currency = "USD") => ({ payment_status: status, txn_id: id, parent_txn_id: parent, mc_gross: amount, mc_currency: currency });

assert.deepEqual(await counted(), { count: 0, unnamed: 0, total: 0 });

// Only at the right address, and only what PayPal confirms.
assert.equal(await send(donation("A", "5.00"), "guess"), 404);
assert.equal(asked.length, 0, "PayPal isn't asked about a message to a wrong address");
paypalSays = "INVALID";
assert.equal(await send(donation("A", "5.00")), 400);
paypalSays = "<html>busy</html>";
assert.equal(await send(donation("A", "5.00")), 503, "PayPal sends it again");
assert.deepEqual(await counted(), { count: 0, unnamed: 0, total: 0 });

// PayPal gets its message back byte for byte.
paypalSays = "VERIFIED";
asked = [];
const raw = "mc_gross=5.00&txn_id=A&payment_status=Completed&charset=windows-1252&first_name=J%F6rg+%26&txn_type=web_accept&mc_currency=USD";
assert.equal(await send(raw), 200);
assert.deepEqual(asked, [["https://ipnpb.paypal.com/cgi-bin/webscr", `cmd=_notify-validate&${raw}`]]);
assert.equal(await send(raw), 200);
assert.deepEqual(await counted(), { count: 1, unnamed: 1, total: 5 }, "the same message twice is one donation");

// Held at first, then completed, under the same number: one donation all along. And in any order.
const held = { payment_status: "Pending", pending_reason: "paymentreview" };
assert.equal(await send(donation("B", "3.10", "USD", held)), 200);
assert.deepEqual(await counted(), { count: 2, unnamed: 2, total: 8.1 });
await send(donation("B", "3.10"));
assert.deepEqual(await counted(), { count: 2, unnamed: 2, total: 8.1 });
await send(donation("B", "3.10", "USD", held));
assert.deepEqual(await counted(), { count: 2, unnamed: 2, total: 8.1 });

// Held, and then PayPal cancels it.
await send(donation("B2", "7.00", "USD", held));
assert.equal((await counted()).total, 15.1);
await send(donation("B2", "7.00", "USD", { payment_status: "Denied" }));
assert.deepEqual(await counted(), { count: 2, unnamed: 2, total: 8.1 });

// Not donations.
for (const type of ["send_money", "express_checkout", "cart", "subscr_signup", ""]) assert.equal(await send(donation(`X${type}`, "50.00", "USD", { txn_type: type })), 200);
assert.equal(await send(""), 200);
assert.equal(await send(later("R0", "unknown", "Refunded", "-50.00")), 200);
assert.equal((await counted()).total, 8.1);

// Other currencies, at the day's rate: 10 / 0.8 * 1.2 and 1000 / 180 * 1.2.
await send(donation("C", "10.00", "GBP"));
await send(donation("D", "1000", "JPY"));
assert.deepEqual(await counted(), { count: 4, unnamed: 4, total: 29.77 });
assert.equal(await send(donation("E", "10.00", "TWD")), 200, "no rate for it");
ratesWork = false;
assert.equal(await send(donation("F", "10.00", "EUR")), 503, "PayPal sends it again");
assert.equal((await counted()).count, 4);

// Money that goes back, in part, in full, and back again, at the first rate.
await send(later("C1", "C", "Refunded", "-4.00", "GBP"));
assert.deepEqual(await counted(), { count: 4, unnamed: 4, total: 23.77 });
await send(later("C2", "C", "Refunded", "-6.00", "GBP"));
await send(later("C2", "C", "Refunded", "-6.00", "GBP"));
assert.deepEqual(await counted(), { count: 4, unnamed: 3, total: 14.77 });
await send(later("A1", "A", "Reversed", "-5.00"));
assert.deepEqual(await counted(), { count: 4, unnamed: 2, total: 9.77 });
await send(later("A1", "A", "Canceled_Reversal", "5.00"));
assert.deepEqual(await counted(), { count: 4, unnamed: 3, total: 14.77 });

// A payment to somebody else's account.
assert.equal(await send(donation("H", "99.00", "USD", { receiver_id: "THEIRS" })), 200);
assert.equal((await counted()).total, 14.77);

// Monthly ones, and nothing about who paid.
await send(donation("G", "2.00", "USD", { txn_type: "subscr_payment" }));
assert.equal((await counted()).total, 16.77);

// A refund that overtakes its donation, and one in two parts that don't divide evenly.
ratesWork = true;
await send(later("I1", "I", "Refunded", "-10.00", "GBP"));
await send(donation("I", "10.00", "GBP"));
await send(donation("J", "10.10", "GBP"));
await send(later("J1", "J", "Refunded", "-5.05", "GBP"));
await send(later("J2", "J", "Refunded", "-5.05", "GBP"));
assert.deepEqual(await counted(), { count: 7, unnamed: 4, total: 16.77 });

const rows = await env.DB.prepare("SELECT json_group_array(json_array(id, status, parent, amount, currency)) AS all_rows FROM payments").first();
assert.ok(!/jo/i.test(rows.all_rows));

// Whoever connects Discord first comes back from PayPal with a code.
Object.assign(env, { DISCORD_ID: "1", DISCORD_SECRET: "s", DISCORD_TOKEN: "t", DISCORD_GUILD: "7", DISCORD_ROLE: "8" });
const join = async (id, name, page = "/donate/paypal") => {
  discord["POST /oauth2/token"] = [200, { access_token: `token-${id}` }];
  discord["GET /users/@me"] = [200, { id, username: `user${id}`, global_name: name }];
  const first = await asks({ env, request: new Request(`https://x/api/discord/connect?back=${page}`) });
  const state = new URL(first.headers.get("Location")).searchParams.get("state");
  const Cookie = `other=1; ${first.headers.get("Set-Cookie").split(";")[0]}`;
  const back = (query) => answered({ env, request: new Request(`https://x/api/discord/callback?${query}`, { headers: { Cookie } }) }).then((r) => r.headers.get("Location"));
  return { state, back, code: async () => new URL(await back(`code=c&state=${state}`)).searchParams.get("custom") };
};
const donors = async () => JSON.parse((await env.DB.prepare("SELECT json_group_object(discord, json_array(name, token, role)) AS d FROM donors").first()).d);
const calls = () => asked.filter(([url]) => url.includes("/guilds/")).map(([url, body]) => `${url.slice(27)} ${body ?? ""}`);

assert.equal(await (await join("1", "x", "//evil/donate/paypal")).back("error=access_denied"), "/donate/paypal");
const ann = await join("100", "Ann", "/de/donate/paypal");
assert.equal(await ann.back("error=access_denied"), "/de/donate/paypal", "cancelled");
assert.equal(await ann.back("code=c&state=other"), "/de/donate/paypal#not-connected", "somebody else's answer");
assert.deepEqual(await donors(), {});
const annCode = await ann.code();
assert.match(annCode, /^[0-9a-f]{32}$/);
assert.deepEqual(await donors(), { 100: ["Ann", "token-100", null] });
assert.deepEqual((await shown()).names, [], "nobody shows up before they paid");

// New to the server: added with the role, and the site gives its permission back.
discord["PUT /guilds/7/members/100"] = [201, {}];
asked = [];
assert.equal(await send(donation("K", "12.00", "USD", { custom: annCode })), 200);
assert.deepEqual(calls(), [`/guilds/7/members/100 {"access_token":"token-100","roles":["8"]}`]);
assert.ok(asked.some(([url]) => url.endsWith("/oauth2/token/revoke")));
assert.deepEqual(await donors(), { 100: ["Ann", null, "given"] });
assert.equal(await send(donation("K", "12.00", "USD", { custom: annCode })), 200);
assert.equal(calls().length, 1, "the same message again asks nothing of Discord");

// There already; the code comes back in PayPal's other field; Discord is busy at first.
const ben = await (await join("200", "Ben")).code();
discord["PUT /guilds/7/members/200"] = [204];
discord["PUT /guilds/7/members/200/roles/8"] = [429, {}];
assert.equal(await send(donation("L", "3.00", "USD", { item_number: ben })), 503);
discord["PUT /guilds/7/members/200/roles/8"] = [204];
assert.equal(await send(donation("L", "3.00", "USD", { item_number: ben })), 200);
assert.equal((await donors())[200][2], "given");

// The code is missing at first and there when PayPal sends the message again.
await send(donation("P", "4.00"));
const eli = await (await join("250", "Eli")).code();
discord["PUT /guilds/7/members/250"] = [201, {}];
await send(donation("P", "4.00", "USD", { memo: `hello ${eli}` }));
await send(donation("P", "4.00", "USD", { custom: ben }));
assert.equal((await shown()).names[0], "Eli");
await env.DB.prepare("DELETE FROM payments WHERE id = 'P'").run();

// Discord says no for good: the donation still counts, and the reason is kept.
const cat = await (await join("300", "discord.gg/ad")).code();
assert.equal(await send(donation("M", "1.00", "USD", { custom: cat })), 200);
assert.deepEqual((await donors())[300], ["", null, `refused: 404 {"code":10007}`]);

// Less than a dollar counts, and brings neither the role nor the name before it's a dollar together
// with their others. (0.40 pounds are 60 cents here, and 95 cents what PayPal makes of a dollar.)
const ivy = async () => (await join("330", "Ivy")).code();
discord["PUT /guilds/7/members/330"] = [201, {}];
const [asksBefore, unnamedBefore] = [calls().length, (await shown()).unnamed];
const firstCode = await ivy();
assert.equal(await send(donation("T", "0.01", "USD", { custom: firstCode })), 200);
assert.equal(await send(donation("U", "0.40", "GBP", { custom: firstCode })), 200);
assert.equal(calls().length, asksBefore, "nothing is asked of Discord");
assert.deepEqual((await donors())[330], ["Ivy", "token-330", null]);
const small = await shown();
assert.deepEqual([small.unnamed, small.names.includes("Ivy"), small.top.some(({ name }) => name === "Ivy")], [unnamedBefore + 2, false, false]);
await send(donation("V", "0.34", "USD", { custom: await ivy() }));
assert.equal(calls().length, asksBefore + 1);
assert.deepEqual([(await shown()).unnamed, (await shown()).names[0]], [unnamedBefore, "Ivy"]);
assert.equal((await shown()).top.find(({ name }) => name === "Ivy").amount, 0.95);
await send(later("V1", "V", "Refunded", "-0.34"));
assert.deepEqual([(await shown()).unnamed, (await shown()).names.includes("Ivy")], [unnamedBefore + 2, false]);
for (const [id, amount, thanked] of [["340", "0.95", true], ["341", "0.89", false]]) {
  discord[`PUT /guilds/7/members/${id}`] = [201, {}];
  await send(donation(`W${id}`, amount, "USD", { custom: await (await join(id, `Kim ${id}`)).code() }));
  assert.equal((await donors())[id][2], thanked ? "given" : null);
  assert.equal((await shown()).names.includes(`Kim ${id}`), thanked);
}
await env.DB.prepare("DELETE FROM payments WHERE id IN ('T', 'U', 'V', 'V1', 'W340', 'W341')").run();

// A donation PayPal holds for longer than the week whoever doesn't donate is kept.
const gus = await (await join("310", "Gus")).code();
discord["PUT /guilds/7/members/310"] = [201, {}];
await send(donation("S", "9.00", "USD", { ...held, custom: gus }));
assert.deepEqual([(await donors())[310], (await shown()).names[0]], [["Gus", null, "given"], "Gus"]);
await env.DB.prepare("UPDATE donors SET started = started - 700000 WHERE discord = '310'").run();
await (await join("320", "Hal")).code();
const before = calls().length;
await send(donation("S", "9.00", "USD", { custom: gus }));
assert.equal(calls().length, before, "the role is given once");
assert.deepEqual((await shown()).top[0], { name: "Ann", amount: 12 });
assert.deepEqual((await shown()).top[1], { name: "Gus", amount: 9 });
await env.DB.prepare("DELETE FROM payments WHERE id = 'S'").run();

// A second donation, a refund of one, and a code nobody has.
const again = await (await join("100", "Ann B.")).code();
await send(donation("N", "2.00", "USD", { custom: again }));
await send(donation("O", "1.00", "USD", { custom: "0".repeat(32) }));
await send(later("L1", "L", "Refunded", "-3.00"));
assert.deepEqual(await shown(), { count: 12, unnamed: 6, total: 32.77, top: [{ name: "Ann B.", amount: 14 }], names: ["Ann B."] });

// Two accounts with one name are two people. An amount that isn't one of the ten highest with Buy Me
// a Coffee's stays private, and so does every name if none are to be shown.
await send(donation("Q", "1.50", "USD", { custom: await (await join("350", "Ann B.")).code() }));
const parts = await shown();
assert.deepEqual([parts.top, parts.names], [[{ name: "Ann B.", amount: 14 }, { name: "Ann B.", amount: 1.5 }], ["Ann B.", "Ann B."]]);
built = { count: 9, unnamed: 0, total: 27, top: Array.from({ length: 9 }, (_, i) => ({ name: `n${i}`, amount: 3 })), names: ["n0"], paypal: parts };
assert.deepEqual((await shown()).top, [{ name: "Ann B.", amount: 14 }]);
assert.equal((await shown()).names.length, 2);
const off = publicParts(built, { names: false });
assert.deepEqual([off.top, off.names, off.unnamed, off.paypal.top, off.paypal.names, off.paypal.unnamed], [[], [], 1, [], [], parts.unnamed + 2]);
built = null;

// A permission Discord never took has run out after a week, even if they donated.
await env.DB.prepare("UPDATE donors SET token = 'old', started = started - 700000 WHERE discord = '350'").run();
await (await join("360", "Fay")).code();
assert.deepEqual((await donors())[350].slice(0, 2), ["Ann B.", null]);
await env.DB.prepare("DELETE FROM payments WHERE id IN ('K', 'L', 'L1', 'M', 'N', 'O', 'Q')").run();

// Who never donated is gone when somebody connects a week later.
await env.DB.prepare("UPDATE donors SET started = started - 700000").run();
await (await join("400", "Dan")).code();
assert.deepEqual(Object.keys(await donors()), ["400"]);

// Together with Buy Me a Coffee's.
const coffee = { count: 7, goal: 100, currency: "USD", total: 25.61, top: [], names: ["a"], unnamed: 1 };
const paypal = await counted();
assert.deepEqual(withPayPal({ ...coffee, paypal }), { ...coffee, count: 14, total: 42.38, unnamed: 5 });
assert.deepEqual(withPayPal(coffee), coffee, "built before PayPal was counted");
const both = withPayPal({ ...coffee, top: [{ name: "Ann", amount: 5.1 }, { name: "Eve", amount: 6 }], names: ["Eve", "Ann"], paypal: { count: 2, unnamed: 0, total: 9.2, top: [{ name: "ann", amount: 5.2 }, { name: "Bo", amount: 4 }], names: ["Bo", "ann"] } });
assert.deepEqual(both.top, [{ name: "Eve", amount: 6 }, { name: "ann", amount: 5.2 }, { name: "Ann", amount: 5.1 }, { name: "Bo", amount: 4 }]);
assert.deepEqual(both.names, ["Bo", "ann", "Eve", "Ann"]);
assert.deepEqual(withPayPal({ ...coffee, currency: "EUR", paypal }), { ...coffee, currency: "EUR" });

// The donate page's numbers when Buy Me a Coffee doesn't answer, and when the database doesn't.
globalThis.caches = { default: { match: async () => undefined, put: async () => {} } };
const page = (DB) =>
  donationsNow({
    env: { DB, BMC_TOKEN: "x", ASSETS: { fetch: async () => Response.json({ ...coffee, paypal: { count: 1, unnamed: 1, total: 5 } }) } },
    request: new Request("https://x/api/donations"),
    waitUntil: () => {},
  }).then((response) => response.json());
assert.equal((await page(undefined)).total, 30.61);
assert.equal((await page(env.DB)).total, 42.38);
assert.equal((await page(undefined)).total, 42.38);

process.stdout.write("paypal: ok\n");
