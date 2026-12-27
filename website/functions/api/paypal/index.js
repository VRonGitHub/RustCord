// How much came through PayPal, for the build: it can't read the site's database itself.
import { summary } from "../../../lib/paypal.js";
import { json } from "../../../lib/respond.js";

export async function onRequestGet({ env }) {
  try {
    return json(await summary(env.DB), 0);
  } catch (error) {
    console.log(`paypal: ${error.message}`);
    return json({ error: "unavailable" }, 0, 503);
  }
}
