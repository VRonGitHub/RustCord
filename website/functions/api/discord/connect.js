// "Connect Discord and donate": to Discord, which sends the donor on to ./callback.js.
import { PAYPAL, askUrl, ready } from "../../../lib/discord.js";

export function onRequestGet({ env, request }) {
  if (!ready(env)) return Response.redirect(PAYPAL, 302);
  const back = new URL(request.url).searchParams.get("back") ?? "";
  const page = /^\/[a-z-]{2,5}\/donate\/paypal$/.test(back) ? back : "/donate/paypal";
  const state = crypto.randomUUID();
  // Shows the callback that the answer is to this visitor's own question.
  return new Response(null, {
    status: 302,
    headers: {
      Location: askUrl(env, state),
      "Set-Cookie": `__Host-discord=${state}${page}; Path=/; Max-Age=600; Secure; HttpOnly; SameSite=Lax`,
      "Cache-Control": "no-store",
    },
  });
}
