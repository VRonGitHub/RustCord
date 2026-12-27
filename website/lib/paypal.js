// Donations through PayPal. PayPal sends a message (an "instant payment notification") about
// every payment to /api/paypal/<key>. record() has PayPal confirm it and keeps the amount in the
// site's database (schema.sql). The payer's name, e-mail address and note are in the message
// too, and are never kept: people pay under their own name there and haven't chosen to show it.
const CONFIRM = "https://ipnpb.paypal.com/cgi-bin/webscr";
const RATES = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";

// What a payment through a donate button arrives as, a one-time and a monthly one. Whatever
// else reaches the account, such as money from a friend, is something else and not counted.
const DONATIONS = new Set(["web_accept", "subscr_payment", "recurring_payment"]);
// What can happen to one later, and whether the money goes or comes back.
const LATER = new Map([["Refunded", -1], ["Reversed", -1], ["Canceled_Reversal", 1]]);

/**
 * Keeps the payment a message is about. Answers "recorded", "ignored" for what isn't a donation
 * and "invalid" for a message PayPal didn't send. It throws when PayPal, the exchange rates or
 * the database don't answer: PayPal then sends the message again later.
 */
export async function record(db, body) {
  const message = new URLSearchParams(body);
  const field = (name) => message.get(name) ?? "";
  const status = field("payment_status");
  const amount = Math.abs(Number(field("mc_gross")));
  const donation = status === "Completed" && DONATIONS.has(field("txn_type"));
  if (!field("txn_id") || !(amount > 0) || !(donation || LATER.has(status))) return "ignored";
  if (!(await confirmed(body))) return "invalid";

  // Only the account the first donation went to: a genuine message can be about another one.
  const first = await db.prepare("SELECT receiver FROM payments WHERE receiver <> '' ORDER BY received LIMIT 1").first();
  if (first && field("receiver_id") && first.receiver !== field("receiver_id")) return "ignored";

  const cents = donation ? await dollarCents(amount, field("mc_currency")) : null;
  if (donation && !cents) return "ignored";
  // PayPal can send a message more than once; the same payment in the same state stays one row.
  // A refund can come before its donation, so it is kept either way and counts once both are here.
  await db
    .prepare("INSERT OR IGNORE INTO payments (id, status, parent, amount, currency, cents, receiver, received) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
    .bind(
      field("txn_id"),
      status,
      donation ? null : field("parent_txn_id"),
      donation ? amount : amount * LATER.get(status),
      field("mc_currency"),
      cents,
      field("receiver_id"),
      Math.floor(Date.now() / 1000),
    )
    .run();
  return "recorded";
}

/**
 * How many donations came through PayPal, how many of them weren't paid back, and their total in
 * dollars: each one's share that is left, at the exchange rate of the day it was made.
 */
export async function summary(db) {
  const row = await db
    .prepare(
      `WITH later AS (SELECT parent, SUM(amount) AS amount FROM payments WHERE parent IS NOT NULL GROUP BY parent),
            kept AS (SELECT MIN(MAX(ROUND(gift.cents * (gift.amount + COALESCE(later.amount, 0)) / gift.amount), 0), gift.cents) AS cents
                     FROM payments AS gift LEFT JOIN later ON later.parent = gift.id WHERE gift.status = 'Completed')
       SELECT COUNT(*) AS count, COALESCE(SUM(cents > 0), 0) AS unnamed, COALESCE(SUM(cents), 0) AS cents FROM kept`,
    )
    .first();
  return { count: row.count, unnamed: row.unnamed, total: row.cents / 100 };
}

/** The donations from Buy Me a Coffee (lib/donations.js) and the ones in their `paypal` as one tally. */
export function withPayPal({ paypal, ...given }) {
  if (!paypal || given.currency !== "USD") return given;
  return {
    ...given,
    count: given.count + paypal.count,
    total: Math.round((given.total + paypal.total) * 100) / 100,
    unnamed: given.unnamed + paypal.unnamed,
  };
}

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
