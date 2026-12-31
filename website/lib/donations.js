// The donations on Buy Me a Coffee, for the donate page and the line about them on the home
// page. Only the build and the /api/donations Function read them, and only what the pages show
// comes out: names people chose to show, the ten highest amounts, the total and how many there
// are. E-mail addresses, messages and the name on the payment never do.
const API = "https://developers.buymeacoffee.com/api/v1/supporters";
const TOP = 10;
const LONGEST_NAME = 32;

/** The goal: everything in donations.json's `costs` together. One with `months` is paid that often. */
export const goalOf = ({ costs }) => costs.reduce((sum, { amount, months = 1 }) => sum + amount * months, 0);

/**
 * Every one-time donation, tallied. `config` is donations.json: its `names` false keeps every
 * name off the site, and its `hide` lists donation IDs whose names stay off it. With `known`, an
 * earlier tally, the first page is all it asks for when no donation has come in since.
 */
export async function donations(token, config, known = null) {
  if (!token) throw new Error("no Buy Me a Coffee token");
  const first = await fetchPage(token, 1);
  const count = Number(first.total) || first.data.length;
  if (known && known.count === count) return known;
  // Five donations to a page, newest first.
  const others = Array.from({ length: (Number(first.last_page) || 1) - 1 }, (_, i) => fetchPage(token, i + 2));
  const rows = [first, ...(await Promise.all(others))].flatMap((page) => page.data);
  // One that comes in meanwhile moves the others down, so one can be on two pages.
  const unique = new Map(rows.map((row) => [row.support_id, row]));
  return { count, ...tally([...unique.values()], config) };
}

async function fetchPage(token, page) {
  const response = await fetch(`${API}?page=${page}`, {
    // Without a User-Agent, which Workers don't send on their own, the API answers 403.
    headers: { Authorization: `Bearer ${token}`, Accept: "application/json", "User-Agent": "donate-page" },
    signal: AbortSignal.timeout(20_000),
  });
  const body = await response.json().catch(() => null);
  if (Array.isArray(body?.data)) return body;
  // An account nobody has donated to yet may get an error in place of an empty list.
  if (/no supporters/i.test(body?.error ?? "")) return { data: [] };
  throw new Error(`Buy Me a Coffee answered ${response.status}`);
}

export function tally(rows, { costs, names = true, hide = [] }) {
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
    // Donations from one address, or under one name, are one person: a second payment can come
    // from another address. The newest one gives the name.
    const keys = [`name ${name.toLowerCase()}`];
    const address = String(row.payer_email || row.support_email || "").trim().toLowerCase();
    if (address) keys.push(`address ${address}`);
    const person = keys.map((key) => people.get(key)).find(Boolean) ?? { name, cents: 0 };
    person.cents += cents;
    for (const key of keys) if (!people.has(key)) people.set(key, person);
  }

  const named = [...new Set(people.values())];
  const top = [...named].sort((a, b) => b.cents - a.cents).slice(0, TOP);
  if (otherCurrency) console.log(`donations: ${otherCurrency} in another currency than ${currency} left out`);
  return {
    goal: goalOf({ costs }),
    currency,
    total: total / 100,
    top: top.map(({ name, cents }) => ({ name, amount: cents / 100 })),
    names: named.map(({ name }) => name),
    unnamed,
  };
}

// The name someone typed, unless their message is private.
function publicName(row) {
  if (Number(row.support_visibility) !== 1 || Number(row.support_hidden)) return null;
  return shownName(row.supporter_name);
}

/** A name made safe to show; null without one, and for names that are an address or an advert. */
export function shownName(text) {
  const name = String(text ?? "")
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
