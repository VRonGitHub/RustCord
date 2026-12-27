// How much came through PayPal, for the build: it can't read the site's database itself. Anybody
// can see this, so it has no more than the donate page shows.
import config from "../../../donations.json" with { type: "json" };
import { publicParts, summary } from "../../../lib/paypal.js";
import { json } from "../../../lib/respond.js";

export async function onRequestGet({ env, request }) {
  try {
    const [paypal, built] = await Promise.all([summary(env.DB, config), env.ASSETS.fetch(new URL("/donations.json", request.url))]);
    const given = built.ok ? await built.json() : { top: [], names: [], unnamed: 0 };
    return json(publicParts({ ...given, paypal }, config).paypal, 0);
  } catch (error) {
    console.log(`paypal: ${error.message}`);
    return json({ error: "unavailable" }, 0, 503);
  }
}
