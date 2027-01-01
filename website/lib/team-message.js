// The RustCord team's message in latest.json: which one, if any, the site publishes.
//
// RustCord checks everything about a message itself (apps/rustcord/src/team_message.rs). The
// site checks it too, so nothing else ever gets into a file every RustCord reads.
import { createPublicKey, verify } from "node:crypto";

// The public half of RustCord's message key, the same as KEY in team_message.rs.
const KEY = "0bc7c9f64a5a60887cfe7c71467a906219b9e92325e6078aa2926cac5ae9b2b9";
const MAX_CHARS = 280;
const LONGEST = 7 * 24 * 3600;
const AHEAD = 24 * 3600;

const signedText = ({ sent, until, text }) => `RustCord team message 1\n${sent}\n${until}\n${text}`;
// The invite its "Join Server" button opens, together with the message it belongs to.
const signedInvite = ({ sent, until, text, invite }) => `RustCord team message invite 1\n${sent}\n${until}\n${invite.code}\n${text}`;
// The server a message that asks whether you want to follow its invite is about.
const signedQuestion = ({ sent, until, text, invite, question }) => `RustCord team message question 1\n${sent}\n${until}\n${question.server}\n${invite.code}\n${text}`;

function genuine(message, now, key) {
  const { sent, until, text, signature, invite, question } = message ?? {};
  if (!Number.isSafeInteger(sent) || !Number.isSafeInteger(until) || sent < 0) return false;
  if (typeof text !== "string" || [...text].length > MAX_CHARS || /[\p{C}\p{Zl}\p{Zp}]/u.test(text)) return false;
  if (sent > now + AHEAD || now >= until || until <= sent || until - sent > LONGEST) return false;
  // (An Ed25519 key as Node wants it: a fixed header, then its 32 bytes.)
  const der = Buffer.from(`302a300506032b6570032100${key}`, "hex");
  const publicKey = createPublicKey({ key: der, format: "der", type: "spki" });
  const signed = (what, by) => typeof by === "string" && /^[0-9a-f]{128}$/.test(by) && verify(null, Buffer.from(what), publicKey, Buffer.from(by, "hex"));
  if (!signed(signedText(message), signature)) return false;
  if (invite === undefined) return question === undefined;
  // (Its code, and the event or the channel the link names.)
  if (typeof invite?.code !== "string" || invite.code.length > 140 || !/^[a-zA-Z0-9-]+(\?[a-z0-9=&]+)?$/.test(invite.code)) return false;
  if (!signed(signedInvite(message), invite.signature)) return false;
  if (question === undefined) return true;
  return typeof question?.server === "string" && /^[1-9]\d{14,19}$/.test(question.server) && signed(signedQuestion(message), question.signature);
}

/** The newest genuine message that hasn't ended, or null. `now` is in seconds. */
export function newestMessage(candidates, now, key = KEY) {
  const [newest] = candidates.filter((message) => genuine(message, now, key)).sort((a, b) => b.sent - a.sent);
  if (!newest) return null;
  const { sent, until, text, signature, invite, question } = newest;
  return {
    ...{ sent, until, text, signature },
    ...(invite && { invite: { code: invite.code, signature: invite.signature } }),
    ...(question && { question: { server: question.server, signature: question.signature } }),
  };
}
