// Donations through PayPal. PayPal sends a message (an "instant payment notification") about
// every payment to /api/paypal/<key>. record() has PayPal confirm it and keeps the amount in the
// site's database (schema.sql). The payer's name, e-mail address and note are in the message
// too, and are never kept: people pay under their own name there and haven't chosen to show it.
// Who connected Discord first (lib/discord.js) is shown under that name, from LEAST on.
import { thank } from "./discord.js";

const CONFIRM = "https://ipnpb.paypal.com/cgi-bin/webscr";
const RATES = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";

// What a payment through a donate button arrives as, a one-time and a monthly one. Whatever
// else reaches the account, such as money from a friend, is something else and not counted.
const DONATIONS = new Set(["web_accept", "subscr_payment", "recurring_payment"]);
// PayPal can hold a payment for days or weeks. The donor has paid by then, so it counts from the
// start, and no longer if it comes to nothing.
const PAID = new Set(["Completed", "Pending"]);
const FAILED = new Set(["Denied", "Failed", "Expired", "Voided"]);
// What can happen to one later, and whether the money goes or comes back.
const LATER = new Map([["Refunded", -1], ["Reversed", -1], ["Canceled_Reversal", 1]]);
const TOP = 10;

// What a Discord account's donations have to come to, in US dollars, for its name on the site and
// the role. PayPal's Donate button has no minimum, so any amount can come in.
export const LEAST = 1;
// Dollars reach an account in another currency at PayPal's own rate, which took 4.4 % in December
// 2026: a dollar arrives as some 95 cents. Nobody who gave LEAST should miss out over that.
const enough = (cents) => cents >= LEAST * 90;

/**
 * Keeps the payment a message is about. Answers "recorded", "ignored" for what isn't a donation
 * and "invalid" for a message PayPal didn't send. It throws when PayPal, the exchange rates, the
 * database or Discord don't answer: PayPal then sends the message again later.
 */
export async function record(env, body) {
  const db = env.DB;
  const message = new URLSearchParams(body);
  const field = (name) => message.get(name) ?? "";
  const status = field("payment_status");
  const amount = Math.abs(Number(field("mc_gross")));
  const donation = PAID.has(status) && DONATIONS.has(field("txn_type"));
  if (!field("txn_id") || !(amount > 0) || !(donation || FAILED.has(status) || LATER.has(status))) {
    // To see what PayPal calls a payment that didn't count. Nothing about who paid.
    console.log(`paypal: status "${status}", type "${field("txn_type")}", reason "${field("pending_reason")}"`);
    return "ignored";
  }
  if (!(await confirmed(body))) return "invalid";

  // Only the account the first donation went to: a genuine message can be about another one.
  const first = await db.prepare("SELECT receiver FROM payments WHERE receiver <> '' ORDER BY received LIMIT 1").first();
  if (first && field("receiver_id") && first.receiver !== field("receiver_id")) return "ignored";

  const cents = donation ? await dollarCents(amount, field("mc_currency")) : null;
  if (donation && !cents) return "ignored";
  const code = donation && /\b[0-9a-f]{32}\b/.exec(`${field("custom")} ${field("item_number")} ${field("memo")}`)?.[0];
  const donor = code ? await db.prepare("SELECT * FROM donors WHERE code = ?").bind(code).first() : null;
  // PayPal can send a message more than once; the same payment in the same state stays one row.
  // A refund can come before its donation, so it is kept either way and counts once both are here.
  await db
    .prepare(
      `INSERT INTO payments (id, status, parent, amount, currency, cents, receiver, received, donor) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (id, status) DO UPDATE SET donor = COALESCE(donor, excluded.donor)`,
    )
    .bind(
      field("txn_id"),
      status,
      LATER.has(status) ? field("parent_txn_id") : null,
      amount * (LATER.get(status) ?? 1),
      field("mc_currency"),
      cents,
      field("receiver_id"),
      Math.floor(Date.now() / 1000),
      donor?.code ?? null,
    )
    .run();
  if (donor) {
    const own = (await gifts(db)).filter(({ discord }) => discord === donor.discord);
    if (enough(own.reduce((sum, { cents }) => sum + cents, 0))) await thank(env, donor);
  }
  return "recorded";
}

// Every donation there is, newest first: its share in US cents that wasn't paid back, at the exchange
// rate of the day it was made, and who connected Discord for it.
async function gifts(db) {
  const { results } = await db
    .prepare(
      `WITH later AS (SELECT parent, SUM(amount) AS amount FROM payments WHERE parent IS NOT NULL GROUP BY parent)
       SELECT MIN(MAX(ROUND(gift.cents * (gift.amount + COALESCE(later.amount, 0)) / gift.amount), 0), gift.cents) AS cents,
              donors.discord, donors.name
       FROM payments AS gift
       LEFT JOIN later ON later.parent = gift.id
       LEFT JOIN donors ON donors.code = gift.donor
       WHERE gift.status = 'Completed' OR (gift.status = 'Pending' AND NOT EXISTS (
         SELECT 1 FROM payments AS next WHERE next.id = gift.id AND next.status IN ('Completed', 'Denied', 'Failed', 'Expired', 'Voided')))
       ORDER BY gift.received DESC, gift.rowid DESC`,
    )
    .all();
  return results;
}

/**
 * How many donations came through PayPal and their total in dollars. For those who connected
 * Discord and gave enough also the ten highest amounts and everyone's names, newest first; `names`
 * false keeps every name off.
 */
export async function summary(db, { names = true } = {}) {
  const all = await gifts(db);
  const people = new Map();
  let total = 0;
  let unnamed = 0;
  for (const { cents, discord, name } of all) {
    if (!cents) continue;
    total += cents;
    if (!names || !name) {
      unnamed++;
      continue;
    }
    const person = people.get(discord) ?? { name, cents: 0, times: 0 };
    person.cents += cents;
    person.times++;
    people.set(discord, person);
  }
  const named = [];
  for (const person of people.values()) {
    if (enough(person.cents)) named.push(person);
    else unnamed += person.times;
  }
  return {
    count: all.length,
    unnamed,
    total: total / 100,
    top: named.toSorted((a, b) => b.cents - a.cents).slice(0, TOP).map(({ name, cents }) => ({ name, amount: cents / 100 })),
    names: named.map(({ name }) => name),
  };
}

/**
 * The donations from Buy Me a Coffee (lib/donations.js) and the ones in their `paypal` as one tally.
 * The same name on both can be two people, so each stays by itself.
 */
export function withPayPal({ paypal, ...given }) {
  if (!paypal || given.currency !== "USD") return given;
  return {
    ...given,
    count: given.count + paypal.count,
    total: Math.round((given.total + paypal.total) * 100) / 100,
    top: highest(given.top, paypal.top),
    names: [...(paypal.names ?? []), ...given.names],
    unnamed: given.unnamed + paypal.unnamed,
  };
}

/**
 * The same two tallies side by side, as they are published for the next build: without amounts that
 * aren't among the ten highest of both together, and without any name if `names` is false.
 */
export function publicParts({ paypal, ...given }, { names = true } = {}) {
  const top = highest(given.top, paypal?.top);
  const part = (tally) => ({
    ...tally,
    top: names ? (tally.top ?? []).filter((one) => top.includes(one)) : [],
    names: names ? (tally.names ?? []) : [],
    unnamed: tally.unnamed + (names ? 0 : (tally.names ?? []).length),
  });
  return { ...part(given), ...(paypal && { paypal: part(paypal) }) };
}

const highest = (one = [], other = []) => [...one, ...other].sort((a, b) => b.amount - a.amount).slice(0, TOP);

// PayPal wants its message back exactly as it came, and answers with one word.
async function confirmed(body) {
  const response = await fetch(CONFIRM, {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded", "User-Agent": "donate-page" },
    body: `cmd=_notify-validate&${body}`,
    signal: AbortSignal.timeout(12_000),
  });
  const answer = (await response.text()).trim();
  if (answer === "VERIFIED") return true;
  if (answer === "INVALID") return false;
  throw new Error(`PayPal answered ${response.status} to a message's check`);
}

// In US cents, the currency of the goal, at the European Central Bank's rate of the day. Null for
// the few currencies it has no rate for.
async function dollarCents(amount, currency) {
  if (currency === "USD") return Math.round(amount * 100);
  const response = await fetch(RATES, { headers: { "User-Agent": "donate-page" }, signal: AbortSignal.timeout(8_000) });
  if (!response.ok) throw new Error(`the exchange rates answered ${response.status}`);
  const rates = new Map([["EUR", 1]]);
  for (const [, code, rate] of (await response.text()).matchAll(/currency=['"]([A-Z]{3})['"]\s+rate=['"]([\d.]+)['"]/g)) rates.set(code, Number(rate));
  if (!rates.has("USD")) throw new Error("the exchange rates have none for the dollar");
  if (!rates.has(currency)) {
    console.log(`paypal: no exchange rate for ${currency}, a donation is left out`);
    return null;
  }
  return Math.round((amount / rates.get(currency)) * rates.get("USD") * 100);
}
