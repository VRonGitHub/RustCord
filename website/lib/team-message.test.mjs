// node website/lib/team-message.test.mjs
import assert from "node:assert/strict";
import { newestMessage } from "./team-message.js";

// The same example as team_message.rs's test, signed with a key made for the tests.
const KEY = "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c";
const NOW = 1800000060;
const good = {
  sent: 1800000000,
  until: 1800003600,
  text: "Voice is back. Thanks for waiting, für alle!",
  signature:
    "4e6210cacd2772d2ea8ae6228418726613b904a9eb55673e56d07f5f9879b2c7f362dff887eed8d5079ff0a9b8499743ec107ebccd0b4d437351f0ff15823e0f",
};
// The same with a "Join Server" button.
const withButton = {
  ...good,
  invite: {
    code: "rust-lounge?event=123456789012345678",
    signature:
      "bcb5e6dc9ea1137a7e6c13bc00800154e19f37111704742b70823a7a00935cc11d3294da928fbce8048eab828c32263748a96b7baf1f6adf6098a39005e6e40e",
  },
};
// The same as a question, whether you want to join that server.
const withQuestion = {
  ...withButton,
  question: {
    server: "123456789012345678",
    signature:
      "3fbcac1de4d032e390c22dabd1abc8b9925c9469a4a8084f9f974a79713e26f377f7b9bdffedd8e127e52622bc3adf1330c32054b17f4189eed65658abe4460e",
  },
};
const published = (message, now = NOW) => newestMessage([null, message], now, KEY);

assert.deepEqual(published({ ...good, extra: "left out" }), good);
assert.equal(published(good, good.until), null, "ended");
assert.equal(published(good, good.sent - 86401), null, "dated too far ahead");
assert.equal(newestMessage([good], NOW), null, "not RustCord's key");
for (const changed of [
  { text: "Voice is down." },
  { text: "" },
  { text: "Two\nlines" },
  { text: "a".repeat(281) },
  { text: 5 },
  { sent: 1800000001 },
  { sent: "1800000000" },
  { until: 1800009999 },
  { until: Infinity },
  { signature: "" },
  { signature: "00".repeat(64) },
  { signature: null },
]) {
  assert.equal(published({ ...good, ...changed }), null, JSON.stringify(changed));
}
for (const nothing of [null, undefined, "text", 5, [], {}]) assert.equal(published(nothing), null);

assert.deepEqual(published({ ...withButton, invite: { ...withButton.invite, extra: "left out" } }), withButton);
for (const changed of [
  { invite: { ...withButton.invite, code: "another" } },
  { invite: { ...withButton.invite, code: ["rust-lounge"] } },
  { invite: { ...withButton.invite, signature: good.signature } },
  { invite: { code: withButton.invite.code } },
  { invite: withButton.invite.code },
  { invite: null },
  { signature: withButton.invite.signature },
]) {
  assert.equal(published({ ...withButton, ...changed }), null, JSON.stringify(changed));
}

assert.deepEqual(published({ ...withQuestion, question: { ...withQuestion.question, extra: "left out" } }), withQuestion);
for (const changed of [
  { question: { ...withQuestion.question, server: "123456789012345679" } },
  { question: { ...withQuestion.question, server: 123456789012345678n } },
  { question: { ...withQuestion.question, server: "0123456789012345678" } },
  { question: { ...withQuestion.question, signature: withButton.invite.signature } },
  { question: { server: withQuestion.question.server } },
  { question: withQuestion.question.server },
  { question: null },
  { invite: undefined },
  { invite: { ...withButton.invite, signature: withQuestion.question.signature } },
]) {
  assert.equal(published({ ...withQuestion, ...changed }), null, Object.keys(changed)[0]);
}
console.log("team-message: ok");
