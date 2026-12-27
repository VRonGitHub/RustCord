// Discord sends donors here with its answer; PayPal is next.
import { connect } from "../../../lib/discord.js";

export async function onRequestGet({ env, request }) {
  const answer = new URL(request.url).searchParams;
  const [, state, page = "/donate/paypal"] = /(?:^|;\s*)__Host-discord=([0-9a-f-]{36})((?:\/[a-z-]{2,5})?\/donate\/paypal)/.exec(request.headers.get("Cookie") ?? "") ?? [];
  // They pressed Cancel.
  if (answer.get("error") === "access_denied") return go(page);
  if (!state || state !== answer.get("state") || !answer.get("code")) return go(`${page}#not-connected`);
  try {
    return go(await connect(env, answer.get("code")));
  } catch (error) {
    console.log(`discord: ${error.message}`);
    return go(`${page}#not-connected`);
  }
}

const go = (to) =>
  new Response(null, {
    status: 302,
    headers: { Location: to, "Set-Cookie": "__Host-discord=; Path=/; Max-Age=0; Secure; HttpOnly; SameSite=Lax", "Cache-Control": "no-store" },
  });
