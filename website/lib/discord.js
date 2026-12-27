// The Discord side of a donation through PayPal: who connected their account before paying, and
// the role they get once PayPal confirms the payment. No bot has to run for this: each step is a
// request to Discord with the bot's token.
import { shownName } from "./donations.js";

const API = "https://discord.com/api/v10";
const CALLBACK = "https://rustcord.app/api/discord/callback";
export const PAYPAL = "https://www.paypal.com/donate/?hosted_button_id=MQZPL8ARUGUG2";
// As long as Discord's permission to add someone to a server lasts.
const WEEK = 7 * 24 * 60 * 60;

/** Whether the site has all it needs to add a donor to the server. */
export const ready = (env) => Boolean(env.DISCORD_ID && env.DISCORD_SECRET && env.DISCORD_TOKEN && env.DISCORD_GUILD && env.DISCORD_ROLE);

/** Where Discord asks whether the site may know who they are and add them to the server. */
export const askUrl = (env, state) =>
  `https://discord.com/oauth2/authorize?${new URLSearchParams({ client_id: env.DISCORD_ID, response_type: "code", redirect_uri: CALLBACK, scope: "identify guilds.join", state })}`;

/**
 * Remembers who said yes under a new code, and answers with PayPal's page for them. PayPal sends
 * the code back with the payment.
 */
export async function connect(env, answer) {
  const form = new URLSearchParams({ grant_type: "authorization_code", code: answer, redirect_uri: CALLBACK, client_id: env.DISCORD_ID, client_secret: env.DISCORD_SECRET });
  const { access_token: token } = await ok(await discord("POST", "/oauth2/token", form));
  const user = await ok(await discord("GET", "/users/@me", null, `Bearer ${token}`));

  const now = Math.floor(Date.now() / 1000);
  const code = [...crypto.getRandomValues(new Uint8Array(16))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  // Whoever connected and didn't donate is forgotten after a week. A permission has run out by then,
  // also one that Discord never took.
  await env.DB.prepare("DELETE FROM donors WHERE started < ? AND code NOT IN (SELECT donor FROM payments WHERE donor IS NOT NULL)").bind(now - WEEK).run();
  await env.DB.prepare("UPDATE donors SET token = NULL WHERE started < ?").bind(now - WEEK).run();
  await env.DB.prepare("INSERT INTO donors (code, discord, name, token, started) VALUES (?, ?, ?, ?, ?)")
    .bind(code, user.id, shownName(user.global_name || user.username) ?? "", token, now)
    .run();
  // PayPal documents both fields for buttons; which one a saved button sends back is up to it.
  return `${PAYPAL}&custom=${code}&item_number=${code}`;
}

/**
 * Adds a donor to the server with the role, or gives them the role if they are there already.
 * It throws when Discord is busy, so that PayPal's message comes again and this gets another try.
 */
export async function thank(env, donor) {
  if (donor.role) return;
  const member = `/guilds/${env.DISCORD_GUILD}/members/${donor.discord}`;
  const bot = `Bot ${env.DISCORD_TOKEN}`;
  // 201 is somebody new. Everything else says nothing about the role: a member keeps their roles.
  const added = donor.token && (await discord("PUT", member, { access_token: donor.token, roles: [env.DISCORD_ROLE] }, bot)).status === 201;
  const given = added ? null : await discord("PUT", `${member}/roles/${env.DISCORD_ROLE}`, null, bot);
  const role = added || given.ok ? "given" : `refused: ${given.status} ${(await given.text()).slice(0, 200)}`;
  if (role !== "given") console.log(`discord: ${role}`);
  await env.DB.prepare("UPDATE donors SET role = ?, token = NULL WHERE code = ?").bind(role, donor.code).run();
  if (donor.token) {
    // The site is done with their account.
    const form = new URLSearchParams({ token: donor.token, client_id: env.DISCORD_ID, client_secret: env.DISCORD_SECRET });
    await discord("POST", "/oauth2/token/revoke", form).catch((error) => console.log(`discord: ${error.message}`));
  }
}

async function discord(method, path, body, authorization) {
  const json = body && !(body instanceof URLSearchParams);
  const response = await fetch(`${API}${path}`, {
    method,
    headers: {
      "User-Agent": "DiscordBot (https://rustcord.app, 1.0)",
      ...(authorization && { Authorization: authorization }),
      ...(json && { "Content-Type": "application/json" }),
    },
    body: json ? JSON.stringify(body) : (body ?? undefined),
    signal: AbortSignal.timeout(6_000),
  });
  if (response.status === 429 || response.status >= 500) throw new Error(`Discord answered ${response.status} to ${method} ${path.split("/")[1]}`);
  return response;
}

async function ok(response) {
  if (!response.ok) throw new Error(`Discord answered ${response.status}: ${(await response.text()).slice(0, 200)}`);
  return response.json();
}
