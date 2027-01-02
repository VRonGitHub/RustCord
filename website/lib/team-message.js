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
// What versions from 0.4.68 on read besides: the bar's colour, and the server its button leads to
// ("" without one), which whoever closes the bar isn't invited to again.
const signedBar = ({ sent, until, text, bar }) => `RustCord team message bar 1\n${sent}\n${until}\n${bar.color}\n${bar.server}\n${text}`;
// A message that isn't for the people in `server`, which its invite leads to.
const signedInvitation = ({ sent, until, server, invite, question, color, text }) =>
  `RustCord team invitation 1\n${sent}\n${until}\n${server}\n${invite}\n${question}\n${color}\n${text}`;

// Whether `value` has nothing in it but `parts`. What the site doesn't know isn't published: it
// may say who a message isn't for. (0.4.68 Beta 1 put the server of its questions into the
// message itself, where older versions don't look, so they asked that server's members too.)
const only = (value, parts) => typeof value === "object" && value !== null && Object.keys(value).every((part) => parts.includes(part));
// An invite's code, and the event or the channel the link names.
const isInvite = (code) => typeof code === "string" && code.length <= 140 && /^[a-zA-Z0-9-]+(\?[a-z0-9=&]+)?$/.test(code);
const isServer = (id) => typeof id === "string" && /^[1-9]\d{14,19}$/.test(id);
const isColor = (name) => typeof name === "string" && /^[A-Z][a-z]{2,15}$/.test(name);

/** The message or invitation in `entry` as latest.json has it, if it's genuine and hasn't ended. */
function genuine(entry, now, key) {
  const { sent, until, text, signature } = entry ?? {};
  if (!Number.isSafeInteger(sent) || !Number.isSafeInteger(until) || sent < 0) return null;
  if (typeof text !== "string" || [...text].length > MAX_CHARS || /[\p{C}\p{Zl}\p{Zp}]/u.test(text)) return null;
  if (sent > now + AHEAD || now >= until || until <= sent || until - sent > LONGEST) return null;
  // (An Ed25519 key as Node wants it: a fixed header, then its 32 bytes.)
  const der = Buffer.from(`302a300506032b6570032100${key}`, "hex");
  const publicKey = createPublicKey({ key: der, format: "der", type: "spki" });
  const signed = (what, by) => typeof by === "string" && /^[0-9a-f]{128}$/.test(by) && verify(null, Buffer.from(what), publicKey, Buffer.from(by, "hex"));

  if ("server" in entry) {
    const { server, invite, question, color } = entry;
    if (!only(entry, ["sent", "until", "text", "server", "invite", "question", "color", "signature"]) || !text) return null;
    if (!isServer(server) || !isInvite(invite) || typeof question !== "boolean" || !isColor(color)) return null;
    return signed(signedInvitation(entry), signature) ? { invitation: entry } : null;
  }
  const { invite, bar } = entry;
  if (!only(entry, ["sent", "until", "text", "signature", "invite", "bar"]) || !signed(signedText(entry), signature)) return null;
  if (invite !== undefined && !(only(invite, ["code", "signature"]) && isInvite(invite.code) && signed(signedInvite(entry), invite.signature))) return null;
  const isBar = () => only(bar, ["color", "server", "signature"]) && isColor(bar.color) && (bar.server === "" || isServer(bar.server));
  if (bar !== undefined && !(isBar() && signed(signedBar(entry), bar.signature))) return null;
  return { message: entry };
}

/**
 * The newest genuine one that hasn't ended, as the part of latest.json it makes, or null:
 * `{ message }` for everyone, or `{ invitation }` for the people who aren't in a server.
 * Versions of RustCord before 0.4.68 only know the first, and can't leave anybody out.
 * `now` is in seconds.
 */
export function newestMessage(candidates, now, key = KEY) {
  const sent = (found) => Object.values(found)[0].sent;
  const [newest] = candidates.map((entry) => genuine(entry, now, key)).filter(Boolean).sort((a, b) => sent(b) - sent(a));
  return newest ?? null;
}
