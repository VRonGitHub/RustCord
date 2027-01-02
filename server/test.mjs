// node --test server/test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { CLAIMABLE_AFTER, handle, HELLO_EVERY, memoryStore, MAX_LOOKUP, networkOf } from "./registry.mjs";
import worker from "./worker.mjs";

const A = "a".repeat(64);
const B = "b".repeat(64);
const C = "c".repeat(64);
// Two RustCords' secrets.
const MINE = "1".repeat(64);
const THEIRS = "2".repeat(64);
const post = (path, body, type = "application/json") =>
  new Request(`http://x${path}`, { method: "POST", headers: type ? { "content-type": type } : {}, body: typeof body === "string" ? body : JSON.stringify(body) });
const get = (path) => new Request(`http://x${path}`);
const call = async (store, now, path, body) => {
  const { every, ...answer } = await (await handle(post(path, body), store, now)).json();
  assert.equal(every, HELLO_EVERY, `${path} answers how often to say hello`);
  return answer;
};

test("the first hello sets the join date; later ones only move last-seen", async () => {
  const store = memoryStore();
  assert.deepEqual(await call(store, 1000, "/v1/hello", { key: A }), { now: 1000, users: { [A]: [1000, 1000] } });
  assert.deepEqual(await call(store, 1300, "/v1/hello", { key: A }), { now: 1300, users: { [A]: [1000, 1300] } });
});

test("hello answers only about yourself; lookup only about who you asked", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A });
  assert.deepEqual(await call(store, 1400, "/v1/hello", { key: B }), { now: 1400, users: { [B]: [1400, 1400] } });
  assert.deepEqual(await call(store, 1500, "/v1/lookup", { keys: [A, C, A] }), { now: 1500, users: { [A]: [1000, 1000] } });
  assert.deepEqual(await call(store, 1500, "/v1/lookup", { keys: [] }), { now: 1500, users: {} });
});

test("bye hides the row; its owner's hello brings it back with the same join date", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A, secret: MINE });
  assert.deepEqual(await call(store, 2000, "/v1/bye", { key: A, secret: MINE }), { now: 2000, users: {} });
  assert.deepEqual((await call(store, 2100, "/v1/lookup", { keys: [A] })).users, {});
  assert.deepEqual((await call(store, 3000, "/v1/hello", { key: A, secret: MINE })).users[A], [1000, 3000]);
});

test("a row belongs to the first secret: no other can say hello for it or hide it", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A, secret: MINE });
  for (const [path, body] of [
    ["/v1/hello", { key: A, secret: THEIRS }],
    ["/v1/bye", { key: A, secret: THEIRS }],
    ["/v1/hello", { key: A }],
    ["/v1/bye", { key: A }],
  ]) {
    assert.equal((await handle(post(path, body), store, 1500)).status, 403, `${path} ${JSON.stringify(body)}`);
  }
  assert.deepEqual((await call(store, 1600, "/v1/lookup", { keys: [A] })).users, { [A]: [1000, 1000] });
  // Only a hash of the secret is kept.
  assert.ok(!JSON.stringify([...store.rows.values()]).includes(MINE));
});

test("a hidden row stays hidden, whoever else says hello for it", async () => {
  const store = memoryStore();
  const DAY = 86_400;
  const shown = async (now) => (await call(store, now, "/v1/lookup", { keys: [A] })).users;
  await call(store, 1000, "/v1/hello", { key: A, secret: MINE });
  await call(store, 2000, "/v1/bye", { key: A, secret: MINE });
  // Someone else's bye answers as it would for a key with no row.
  assert.deepEqual(await call(store, 2100, "/v1/bye", { key: A, secret: THEIRS }), await call(store, 2100, "/v1/bye", { key: C, secret: THEIRS }));
  // Their hello is refused, with a secret and without one, for as long as its
  // owner's RustCord is started now and then (each start says bye).
  for (const now of [2200, 20 * DAY, 40 * DAY, 60 * DAY]) {
    for (const body of [{ key: A, secret: THEIRS }, { key: A }]) {
      assert.equal((await handle(post("/v1/hello", body), store, now)).status, 403);
    }
    assert.deepEqual(await shown(now), {});
    await call(store, now + 5000, "/v1/bye", { key: A, secret: MINE });
  }
  // Only the day of that is kept, not the time.
  assert.equal(store.rows.get(A).seen, 60 * DAY);
  // Its owner shows it again, with its date.
  assert.deepEqual((await call(store, 61 * DAY, "/v1/hello", { key: A, secret: MINE })).users[A], [1000, 61 * DAY]);
});

test("a hidden row whose owner has been gone for 30 days starts over", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A, secret: MINE });
  await call(store, 2000, "/v1/bye", { key: A, secret: MINE });
  const later = 1 + CLAIMABLE_AFTER;
  assert.equal((await handle(post("/v1/hello", { key: A }), store, later)).status, 403);
  // (A RustCord reinstalled with its settings deleted.) The old date isn't shown.
  assert.deepEqual((await call(store, later, "/v1/hello", { key: A, secret: THEIRS })).users[A], [later, later]);
  // So does one from before rows had owners: nobody can tell whose it is.
  const old = memoryStore(new Map([[B, { joined: 500, seen: 600, hidden: true, owner: null }]]));
  assert.deepEqual((await call(old, 2300, "/v1/hello", { key: B, secret: THEIRS })).users[B], [2300, 2300]);
});

test("rows from before owners existed are claimed by the first secret", async () => {
  const store = memoryStore(new Map([[A, { joined: 500, seen: 600, hidden: false, owner: null }]]));
  // RustCords without a secret still reach a row nobody has claimed.
  assert.deepEqual((await call(store, 700, "/v1/hello", { key: A })).users[A], [500, 700]);
  assert.deepEqual((await call(store, 800, "/v1/hello", { key: A, secret: MINE })).users[A], [500, 800]);
  assert.equal((await handle(post("/v1/hello", { key: A }), store, 900)).status, 403);
  assert.equal((await handle(post("/v1/hello", { key: A, secret: THEIRS }), store, 900)).status, 403);
  // A bye claims it too, so turning the badge back on keeps its date.
  const hidden = memoryStore(new Map([[B, { joined: 500, seen: 600, hidden: false, owner: null }]]));
  await call(hidden, 700, "/v1/bye", { key: B, secret: MINE });
  assert.deepEqual((await call(hidden, 800, "/v1/hello", { key: B, secret: MINE })).users[B], [500, 800]);
});

test("a row nobody said hello for in 30 days can be claimed by another secret", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A, secret: MINE });
  assert.equal((await handle(post("/v1/hello", { key: A, secret: THEIRS }), store, 1000 + CLAIMABLE_AFTER)).status, 403);
  const later = 1001 + CLAIMABLE_AFTER;
  assert.equal((await handle(post("/v1/hello", { key: A }), store, later)).status, 403);
  assert.deepEqual((await call(store, later, "/v1/hello", { key: A, secret: THEIRS })).users[A], [1000, later]);
  assert.equal((await handle(post("/v1/hello", { key: A, secret: MINE }), store, later + 1)).status, 403);
});

test("the rows can't be listed, and only hashed keys are accepted", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A });
  for (const path of ["/v1/users", "/v1/lookup", "/v1/hello", "/"]) {
    assert.equal((await handle(get(path), store)).status, 404, path);
  }
  for (const body of [{ key: "123456789012345678" }, { key: A.toUpperCase() }, { key: A + "a" }, {}, "nope", { key: B, secret: "short" }, { key: B, secret: 1 }, { key: B, secret: null }]) {
    assert.ok((await handle(post("/v1/hello", body), store, 1000)).status >= 400, JSON.stringify(body));
  }
  const tooMany = Array.from({ length: MAX_LOOKUP + 1 }, (_, i) => i.toString(16).padStart(64, "0"));
  for (const body of [{ keys: "x" }, { keys: [A, "123"] }, { keys: tooMany }, {}]) {
    assert.ok((await handle(post("/v1/lookup", body), store, 1000)).status >= 400, JSON.stringify(body).slice(0, 60));
  }
  assert.equal(store.rows.size, 1);
});

test("only JSON requests are read, so a web page can't write rows through a browser", async () => {
  const store = memoryStore();
  for (const type of [null, "text/plain", "text/plain;charset=UTF-8", "application/x-www-form-urlencoded"]) {
    assert.equal((await handle(post("/v1/hello", { key: A }, type), store, 1000)).status, 415, String(type));
  }
  assert.equal(store.rows.size, 0);
  assert.equal((await handle(post("/v1/hello", { key: A }, "Application/JSON; charset=utf-8"), store, 1000)).status, 200);
  assert.equal(store.rows.size, 1);
});

/** Cloudflare's `ratelimits` binding: so many of one key, and then no more. */
const limiter = (most) => {
  const seen = new Map();
  return {
    seen,
    async limit({ key }) {
      seen.set(key, (seen.get(key) ?? 0) + 1);
      return { success: seen.get(key) <= most };
    },
  };
};

test("whoever asks for far too much is turned away before anything is read", async () => {
  const store = { get: assert.fail, put: assert.fail, lookup: assert.fail };
  const limits = { request: async () => false, newRow: assert.fail };
  for (const [path, body] of [
    ["/v1/hello", { key: A, secret: MINE }],
    ["/v1/bye", { key: A, secret: MINE }],
    ["/v1/lookup", { keys: [A] }],
  ]) {
    const answer = await handle(post(path, body), store, 1000, limits);
    assert.equal(answer.status, 429, path);
    assert.equal(answer.headers.get("retry-after"), "60");
  }
});

test("too many new rows are refused, while everyone who has one keeps it", async () => {
  const store = memoryStore();
  await call(store, 1000, "/v1/hello", { key: A, secret: MINE });
  await call(store, 1000, "/v1/hello", { key: C, secret: MINE });
  await call(store, 1100, "/v1/bye", { key: C, secret: MINE });
  const full = { request: async () => true, newRow: async () => false };
  const status = async (path, body) => (await handle(post(path, body), store, 2000, full)).status;
  assert.equal(await status("/v1/hello", { key: B, secret: THEIRS }), 429);
  assert.equal(store.rows.size, 2);
  // One that changes hands counts as new.
  const gone = async (path, body) => (await handle(post(path, body), store, 2001 + CLAIMABLE_AFTER, full)).status;
  assert.equal(await gone("/v1/hello", { key: C, secret: THEIRS }), 429);
  assert.equal(store.rows.get(C).hidden, true);
  // Your own, in any way.
  for (const path of ["/v1/hello", "/v1/bye", "/v1/hello"]) assert.equal(await status(path, { key: A, secret: MINE }), 200, path);
  assert.equal(await status("/v1/lookup", { keys: [A, B] }), 200);
  assert.deepEqual(store.rows.get(A), { ...store.rows.get(A), joined: 1000, seen: 2000, hidden: false });
});

test("requests are counted by network: an IPv4 address, or 48 bits of an IPv6 one", () => {
  assert.equal(networkOf("203.0.113.7"), "203.0.113.7");
  for (const same of ["2001:db8:1::", "2001:db8:1:ffff::1", "2001:0DB8:0001:2:3:4:5:6"]) assert.equal(networkOf(same), "2001:db8:1", same);
  assert.equal(networkOf("2001:db8:2::1"), "2001:db8:2");
  assert.equal(networkOf("2001::1"), "2001:0:0");
  assert.equal(networkOf("2001::3:4:5:6:7:8"), "2001:0:3");
  assert.equal(networkOf("::1"), "0:0:0");
});

test("on Cloudflare: one network is stopped, the others are not, and without counters all are let through", async () => {
  const lookup = (address) => {
    const request = post("/v1/lookup", { keys: [] });
    if (address) request.headers.set("cf-connecting-ip", address);
    return request;
  };
  const env = { REQUESTS: limiter(2) };
  const status = async (address, on = env) => (await worker.fetch(lookup(address), on)).status;
  assert.deepEqual([await status("203.0.113.7"), await status("203.0.113.7"), await status("203.0.113.7")], [200, 200, 429]);
  assert.equal(await status("203.0.113.8"), 200);
  assert.deepEqual([await status("2001:db8:1::1"), await status("2001:db8:1:5::2"), await status("2001:db8:1:6::3")], [200, 200, 429]);
  // No address, no counters, or counters that fail: nobody is locked out.
  for (let i = 0; i < 5; i++) assert.equal(await status(null), 200);
  for (let i = 0; i < 5; i++) assert.equal(await status("203.0.113.7", {}), 200);
  const error = console.error;
  console.error = () => {};
  const broken = { REQUESTS: { limit: () => Promise.reject(new Error("down")) } };
  for (let i = 0; i < 5; i++) assert.equal(await status("203.0.113.7", broken), 200);
  console.error = error;
  // The Pages project of an older address hands everything on, the sender's address with it.
  const asked = [];
  const old = { REGISTRY: { fetch: async (r) => (asked.push(r.headers.get("cf-connecting-ip")), worker.fetch(r, env)) } };
  assert.equal(await status("203.0.113.7", old), 429);
  assert.equal(await status("203.0.113.9", old), 200);
  assert.deepEqual(asked, ["203.0.113.7", "203.0.113.9"]);
});

test("new rows are counted by network and all together", async () => {
  const rows = new Map();
  const DB = {
    prepare: (sql) => ({
      bind: (key, joined, seen, hidden, owner) => ({
        first: async () => rows.get(key) ?? null,
        run: async () => void rows.set(key, { joined, seen, hidden, owner }),
      }),
    }),
  };
  const env = { DB, REQUESTS: limiter(100), NEW_ROWS: limiter(2), NEW_ROWS_ALL: limiter(3) };
  const hello = async (n, address, secret = MINE) => {
    const request = post("/v1/hello", { key: n.toString(16).padStart(64, "0"), secret });
    request.headers.set("cf-connecting-ip", address);
    return (await worker.fetch(request, env)).status;
  };
  assert.deepEqual([await hello(1, "203.0.113.1"), await hello(2, "203.0.113.1"), await hello(3, "203.0.113.1")], [200, 200, 429]);
  assert.deepEqual([await hello(4, "203.0.113.2"), await hello(5, "203.0.113.3")], [200, 429]);
  assert.equal(rows.size, 3);
  // A row that exists says hello as before.
  assert.equal(await hello(1, "203.0.113.1"), 200);
});
