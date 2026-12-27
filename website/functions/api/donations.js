// The newest donations, for the donate page. Buy Me a Coffee is asked only while somebody
// looks at that page, and at most every half minute per Cloudflare location: one request,
// or one per five donations when there is a new one. The ones through PayPal are in the site's
// own database.
import config from "../../donations.json" with { type: "json" };
import { donations } from "../../lib/donations.js";
import { summary, withPayPal } from "../../lib/paypal.js";
import { json } from "../../lib/respond.js";

const FRESH_SECONDS = 30;
let last = null;

export async function onRequestGet({ env, request, waitUntil }) {
  // Only the finished tally is kept, never Buy Me a Coffee's answer: that has e-mail addresses.
  const key = new URL("/api/donations", request.url).href;
  const kept = await caches.default.match(key);
  if (kept) return kept;

  // Where one of the two doesn't answer, its numbers from before stay.
  const before = last ?? (await builtDonations(env, request.url).catch(() => null));
  const instead = (value) => (error) => {
    console.log(`donations: ${error.message}`);
    return value;
  };
  const [given, paypal] = await Promise.all([
    donations(env.BMC_TOKEN, config, before).catch(instead(before)),
    summary(env.DB, config).catch(instead(before?.paypal)),
  ]);
  if (!given) return json({ error: "unavailable" }, 0, 503);
  last = { ...given, paypal };
  const answer = json(withPayPal(last), FRESH_SECONDS);
  waitUntil(caches.default.put(key, answer.clone()));
  return answer;
}

// The donations this copy of the site was built with.
async function builtDonations(env, url) {
  const response = await env.ASSETS.fetch(new URL("/donations.json", url));
  return response.ok ? response.json() : null;
}
