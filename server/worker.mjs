// Cloudflare Worker entry: the registry with its rows in a D1 database
// (binding `DB`, table from schema.sql). See README.md for deploying it.

import { handle, networkOf } from "./registry.mjs";

function d1Store(db) {
  return {
    async get(key) {
      const row = await db.prepare("SELECT joined, seen, hidden, owner FROM users WHERE k = ?1").bind(key).first();
      return row && { joined: row.joined, seen: row.seen, hidden: row.hidden !== 0, owner: row.owner ?? null };
    },
    async put(key, row) {
      await db
        .prepare(
          "INSERT INTO users (k, joined, seen, hidden, owner) VALUES (?1, ?2, ?3, ?4, ?5) " +
            "ON CONFLICT(k) DO UPDATE SET joined = ?2, seen = ?3, hidden = ?4, owner = ?5",
        )
        .bind(key, row.joined, row.seen, row.hidden ? 1 : 0, row.owner)
        .run();
    },
    async lookup(keys) {
      const marks = keys.map((_, i) => `?${i + 1}`).join(", ");
      const { results } = await db.prepare(`SELECT k, joined, seen FROM users WHERE hidden = 0 AND k IN (${marks})`).bind(...keys).all();
      const users = {};
      for (const row of results) users[row.k] = [row.joined, row.seen];
      return users;
    },
  };
}

/**
 * How much one network may ask for, counted by Cloudflare for a minute and
 * never stored (the `ratelimits` of wrangler.toml; without them nothing is
 * counted). If the counting fails, the request is let through.
 */
function limitsOf(request, env) {
  const address = request.headers.get("cf-connecting-ip");
  const network = address && networkOf(address);
  const within = async (limiter, key) => {
    if (!limiter || !key) return true;
    try {
      return (await limiter.limit({ key })).success;
    } catch (e) {
      console.error(e);
      return true;
    }
  };
  return {
    request: () => within(env.REQUESTS, network),
    newRow: async () => (await within(env.NEW_ROWS, network)) && (await within(env.NEW_ROWS_ALL, "all")),
  };
}

export default {
  async fetch(request, env) {
    try {
      // (A Pages project that only keeps an older address alive: pages/wrangler.example.toml.)
      if (env.REGISTRY) return await env.REGISTRY.fetch(request);
      return await handle(request, d1Store(env.DB), undefined, limitsOf(request, env));
    } catch (e) {
      console.error(e);
      return new Response(JSON.stringify({ error: "server error" }), { status: 500, headers: { "content-type": "application/json" } });
    }
  },
};
