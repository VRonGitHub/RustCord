// The donations on Buy Me a Coffee, for the donate page and the line about them on the home
// page. Only the build reads them, so the API token never leaves it, and only what the pages
// show comes out: names people chose to show, the ten highest amounts and the total. E-mail
// addresses, messages and the name on the payment never do.
const API = "https://developers.buymeacoffee.com/api/v1/supporters";
const TOP = 10;
const LONGEST_NAME = 32;

/**
 * Every one-time donation, tallied. `names` false keeps every name off the site, and `hide`
 * lists donation IDs whose names stay off it.
 */
export async function donations(token, { goal, names, hide }) {
  const rows = [];
  for (let page = 1, last = 1; page <= last; page++) {
    const response = await fetch(`${API}?page=${page}`, {
      headers: { Authorization: `Bearer ${token}`, Accept: "application/json" },
      signal: AbortSignal.timeout(20_000),
    });
    const body = await response.json().catch(() => null);
    if (Array.isArray(body?.data)) rows.push(...body.data);
    // An account nobody has donated to yet may get an error in place of an empty list.
    else if (!/no supporters/i.test(body?.error ?? "")) throw new Error(`Buy Me a Coffee answered ${response.status}`);
    last = Number(body.last_page) || 1;
  }
  return tally(rows, { goal, names, hide });
}

export function tally(rows, { goal, names = true, hide = [] }) {
  const counted = rows
    .map((row) => ({ row, cents: Math.round(Number(row.support_coffees) * Number(row.support_coffee_price) * 100) }))
    .filter(({ row, cents }) => cents > 0 && !Number(row.is_refunded))
    .sort((a, b) => String(b.row.support_created_on).localeCompare(String(a.row.support_created_on)));

  // One currency for the total and the goal: the one most donations came in.
  const currencies = new Map();
  for (const { row } of counted) currencies.set(row.support_currency, (currencies.get(row.support_currency) ?? 0) + 1);
  const currency = [...currencies].sort((a, b) => b[1] - a[1])[0]?.[0] ?? "USD";

  const people = new Map();
  let total = 0;
  let unnamed = 0;
  let otherCurrency = 0;
  for (const { row, cents } of counted) {
    if (row.support_currency !== currency) {
      otherCurrency++;
      continue;
    }
    total += cents;
    const name = names && !hide.includes(row.support_id) ? publicName(row) : null;
    if (!name) {
      unnamed++;
      continue;
    }
    // Donations from one address are one person, under the name of the newest one.
    const key = String(row.payer_email || row.support_email || `#${row.support_id}`).trim().toLowerCase();
    const person = people.get(key);
    if (person) person.cents += cents;
    else people.set(key, { name, cents });
  }

  const named = [...people.values()];
  const top = [...named].sort((a, b) => b.cents - a.cents).slice(0, TOP);
  if (otherCurrency) console.log(`donations: ${otherCurrency} in another currency than ${currency} left out`);
  return {
    goal,
    currency,
    total: total / 100,
    top: top.map(({ name, cents }) => ({ name, amount: cents / 100 })),
    names: named.map(({ name }) => name),
    unnamed,
  };
}

// The name someone typed, made safe to show; null when their message is private, without a name,
// and for names that are an address or an advert.
function publicName(row) {
  if (Number(row.support_visibility) !== 1 || Number(row.support_hidden)) return null;
  const name = String(row.supporter_name ?? "")
    .normalize("NFC")
    .replace(/\p{C}/gu, "")
    .replace(/\p{Z}+/gu, " ")
    .replace(/(\p{M}{2})\p{M}+/gu, "$1")
    .trim();
  if (!name || /^(someone|anonymous)$/i.test(name)) return null;
  if (/:\/\/|www\.|\S@\S+\.\S|\w\.(com|net|org|gg|io|me|tv|app|dev|shop|store|xyz|ru|top|link)\b/i.test(name)) return null;
  const letters = [...name];
  return letters.length > LONGEST_NAME ? `${letters.slice(0, LONGEST_NAME - 1).join("").trimEnd()}…` : name;
}
