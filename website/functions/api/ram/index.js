// The RAM leaderboard: the list, and a RustCord's report of its average (lib/ram.js).
import { list, posted, ready, report } from "../../../lib/ram.js";
import { json } from "../../../lib/respond.js";

const FRESH_SECONDS = 5 * 60;

export async function onRequestGet({ env, request, waitUntil }) {
  const key = new URL("/api/ram", request.url).href;
  const kept = await caches.default.match(key);
  if (kept) return kept;
  if (!ready(env)) return json({ error: "unavailable" }, 0, 503);
  try {
    const answer = json(await list(env, seconds()), FRESH_SECONDS);
    waitUntil(caches.default.put(key, answer.clone()));
    return answer;
  } catch (error) {
    console.log(`ram: ${error.message}`);
    return json({ error: "unavailable" }, 0, 503);
  }
}

export const onRequestPost = ({ env, request }) => answer(env, request, report);

/** Does `what` with what a RustCord posted: 204, 400 for nonsense, 403 with a reason, 404 for somebody unknown, or 429 for a record that came too soon. */
export async function answer(env, request, what) {
  if (!ready(env)) return json({ error: "unavailable" }, 0, 503);
  const body = await posted(request);
  if (!body) return json({ error: "unreadable" }, 0, 400);
  try {
    const done = await what(env, body, seconds());
    if (done === null) return json({ error: "unreadable" }, 0, 400);
    if (typeof done === "string") return json({ error: done }, 0, done === "early" ? 429 : 403);
    return done ? new Response(null, { status: 204, headers: { "Cache-Control": "no-store" } }) : json({ error: "unknown" }, 0, 404);
  } catch (error) {
    console.log(`ram: ${error.message}`);
    return json({ error: "unavailable" }, 0, 503);
  }
}

const seconds = () => Math.floor(Date.now() / 1000);
