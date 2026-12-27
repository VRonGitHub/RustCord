// node --no-warnings website/lib/paypal.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { onRequestGet as donationsNow } from "../functions/api/donations.js";
import { onRequestPost } from "../functions/api/paypal/[key].js";
import { onRequestGet } from "../functions/api/paypal/index.js";
import { withPayPal } from "./paypal.js";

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
});

// PayPal, the exchange rates and Buy Me a Coffee.
let paypalSays = "VERIFIED";
let ratesWork = true;
let asked = [];
globalThis.fetch = async (url, options = {}) => {
  asked.push([String(url), options.body]);
  if (String(url).startsWith("https://ipnpb.paypal.com/")) return new Response(paypalSays);
  if (String(url).startsWith("https://www.ecb.europa.eu/")) return ratesWork ? new Response(RATES) : new Response("", { status: 503 });
  throw new Error("no answer");
};
console.log = () => {};

const env = { DB: database(), PAYPAL_KEY: KEY };
const send = async (fields, key = KEY) => {
  const body = typeof fields === "string" ? fields : new URLSearchParams(fields).toString();
  const request = new Request(`https://x/api/paypal/${key}`, { method: "POST", body });
  return (await onRequestPost({ env, params: { key }, request })).status;
};
const counted = async () => (await onRequestGet({ env })).json();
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

// Pending first, then completed, under the same number.
assert.equal(await send(donation("B", "3.10", "USD", { payment_status: "Pending" })), 200);
assert.equal((await counted()).count, 1);
await send(donation("B", "3.10"));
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

// Together with Buy Me a Coffee's.
const coffee = { count: 7, goal: 100, currency: "USD", total: 25.61, top: [], names: ["a"], unnamed: 1 };
const paypal = await counted();
assert.deepEqual(withPayPal({ ...coffee, paypal }), { ...coffee, count: 14, total: 42.38, unnamed: 5 });
assert.deepEqual(withPayPal(coffee), coffee, "built before PayPal was counted");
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
