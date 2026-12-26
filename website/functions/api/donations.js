// The newest donations, for the donate page. Buy Me a Coffee is asked only while somebody
// looks at that page, and at most every half minute per Cloudflare location: one request,
// or one per five donations when there is a new one.
import config from "../../donations.json";
import { donations } from "../../lib/donations.js";
import { json } from "../../lib/respond.js";

const FRESH_SECONDS = 30;
let last = null;

export async function onRequestGet({ env, request, waitUntil }) {
  // Only the finished tally is kept, never Buy Me a Coffee's answer: that has e-mail addresses.
  const key = new URL("/api/donations", request.url).href;
  const kept = await caches.default.match(key);
  if (kept) return kept;

  let given = last;
  try {
    given ??= await builtDonations(env, request.url);
    given = last = await donations(env.BMC_TOKEN, config, given);
  } catch (error) {
    console.log(`donations: ${error.message}`);
    if (!given) return json({ error: "unavailable" }, 0, 503);
  }
  const answer = json(given, FRESH_SECONDS);
  waitUntil(caches.default.put(key, answer.clone()));
  return answer;
}

// The donations this copy of the site was built with.
async function builtDonations(env, url) {
  const response = await env.ASSETS.fetch(new URL("/donations.json", url));
  return response.ok ? response.json() : null;
}
