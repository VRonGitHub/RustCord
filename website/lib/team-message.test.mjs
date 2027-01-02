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
// With a "Join Server" button.
const withButton = {
  ...good,
  invite: {
    code: "rust-lounge?event=123456789012345678",
    signature:
      "bcb5e6dc9ea1137a7e6c13bc00800154e19f37111704742b70823a7a00935cc11d3294da928fbce8048eab828c32263748a96b7baf1f6adf6098a39005e6e40e",
  },
};
// In a green bar, which says where the button leads.
const inGreen = {
  ...withButton,
  bar: {
    color: "Green",
    server: "123456789012345678",
    signature:
      "1bb92d0efea5f314aef526c597fcbf11d6df55a26ab0cbacbec39e6428dc7d24ed48d0575b0c13b1bddc9ffbfe32a43b5949129db03c4c037eb6881de914cd0a",
  },
};
// A question whether you want to join a server, for the people who aren't in it.
const question = {
  sent: 1800000000,
  until: 1800003600,
  text: "Do you want to join?",
  server: "123456789012345678",
  invite: "rust-lounge",
  question: true,
  color: "Blue",
  signature:
    "36011abd266307fbd4fea7bd1483c636c89229ec239814971bb784c525affdddb52f6475535f255e70051758c6b8a5720f912b47a87329de39f4e9c32e8b8302",
};
// The same in the bar.
const inBar = {
  ...question,
  question: false,
  signature:
    "848f427bc2fa93b7b7563bafedaa0c2082ce0ffcbd228f269ea738a1500dd1ffe81810bcd8029f58fd793d71cef9a4a37e905934a25c8712680f9ed7ee399a0a",
};
const published = (message, now = NOW) => newestMessage([null, message], now, KEY);

assert.deepEqual(published(good), { message: good });
assert.equal(published({ ...good, extra: "?" }), null, "something the site doesn't know");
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

assert.deepEqual(published(withButton), { message: withButton });
for (const changed of [
  { invite: { ...withButton.invite, extra: "?" } },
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

assert.deepEqual(published(inGreen), { message: inGreen });
for (const changed of [
  { bar: { ...inGreen.bar, color: "Red" } },
  { bar: { ...inGreen.bar, color: "green" } },
  { bar: { ...inGreen.bar, server: "123456789012345679" } },
  { bar: { ...inGreen.bar, server: "" } },
  { bar: { ...inGreen.bar, server: undefined } },
  { bar: { ...inGreen.bar, extra: "?" } },
  { bar: { color: "Green", server: "" } },
  { bar: "Green" },
  { bar: null },
  { color: "Green" },
]) {
  assert.equal(published({ ...inGreen, ...changed }), null, JSON.stringify(changed));
}

// What leaves people out never stands where versions look that can't leave anybody out.
for (const one of [question, inBar]) assert.deepEqual(published(one), { invitation: one });
for (const changed of [
  { extra: "?" },
  { sent: 1800000001 },
  { until: 1800009999 },
  { text: "Do you want to leave?" },
  { text: "" },
  { server: "123456789012345679" },
  { server: 123456789012345678n },
  { server: "0123456789012345678" },
  { server: undefined },
  { invite: "another" },
  { invite: withButton.invite },
  { invite: undefined },
  { question: false },
  { question: "true" },
  { question: undefined },
  { color: "Red" },
  { color: undefined },
  { signature: good.signature },
]) {
  assert.equal(published({ ...question, ...changed }), null, Object.keys(changed)[0]);
}
const { server, invite, question: asks, color, ...bare } = question;
assert.equal(published(bare), null, "a question made into a message for everyone");
// (A question as 0.4.68 Beta 1 sent it: everything but the newest versions shows it to everyone.)
const first = {
  server: "123456789012345678",
  signature:
    "3fbcac1de4d032e390c22dabd1abc8b9925c9469a4a8084f9f974a79713e26f377f7b9bdffedd8e127e52622bc3adf1330c32054b17f4189eed65658abe4460e",
};
assert.equal(published({ ...withButton, question: first }), null, "the first kind of question");

// Only one is up at a time, the newest. (Of two sent in the same second, the one given first.)
assert.deepEqual(newestMessage([question, good], NOW, KEY), { invitation: question });
assert.deepEqual(newestMessage([good, question], NOW, KEY), { message: good });
console.log("team-message: ok");
