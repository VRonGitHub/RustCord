// Where PayPal reports payments: /api/paypal/<key>. Only PayPal's settings and this Function
// (secret PAYPAL_KEY) know the key, so nobody can have payments to another account counted here.
import { record } from "../../../lib/paypal.js";

const LONGEST = 32 * 1024;

export async function onRequestPost({ env, params, request }) {
  if (!env.PAYPAL_KEY || params.key !== env.PAYPAL_KEY) return answer(404);
  const body = await request.text();
  if (body.length > LONGEST) return answer(413);
  try {
    const result = await record(env.DB, body);
    console.log(`paypal: ${result}`);
    return answer(result === "invalid" ? 400 : 200);
  } catch (error) {
    // Anything but 200, and PayPal tries again, for up to four days.
    console.log(`paypal: ${error.message}`);
    return answer(503);
  }
}

const answer = (status) => new Response(null, { status, headers: { "Cache-Control": "no-store" } });
