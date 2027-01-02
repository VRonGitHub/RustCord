// Builds the site into dist/: every page in every language, from src/ and static/.
//
//   node build.mjs            fetch the newest release and the star count from GitHub
//   node build.mjs --offline  use the numbers from the last build (dist/build.json)
//
// With BMC_TOKEN set, the donations come from Buy Me a Coffee; without it, from the live site.
//
// Templates use {{kind:value}}:
//   {{t:key}}       a translated string: HTML-escaped, with [label](link), **bold** and
//                   {placeholders} filled from the page's values
//   {{a:key}}       a translated string for an attribute: escaped, markup removed,
//                   placeholders left for app.js
//   {{href:/path}}  a path in the page's language (/download → /de/download)
//   {{v:name}}      a value from the build, escaped
//   {{raw:name}}    HTML made by the build
//   {{asset:/f}}    a static file's URL with its content hash, so browsers never keep an
//                   old copy

import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { donations, goalOf } from "./lib/donations.js";
import { LEAST, publicParts, withPayPal } from "./lib/paypal.js";
import { newestMessage } from "./lib/team-message.js";
import { REPO, RELEASES_URL, REPO_URL, assetUrl, changelog, releases, stars } from "./lib/github.js";

const ROOT = dirname(fileURLToPath(import.meta.url));
const SRC = join(ROOT, "src");
const DIST = join(ROOT, "dist");
const SITE = "https://rustcord.app";

// English at the root, every other language under its own folder.
const LOCALES = [
  { code: "en", path: "", name: "English", og: "en_US" },
  { code: "es", path: "es", name: "Español", og: "es_ES" },
  { code: "zh-Hans", path: "zh", name: "简体中文", og: "zh_CN" },
  { code: "pt-BR", path: "pt-br", name: "Português (Brasil)", og: "pt_BR" },
  { code: "fr", path: "fr", name: "Français", og: "fr_FR" },
  { code: "de", path: "de", name: "Deutsch", og: "de_DE" },
  { code: "ja", path: "ja", name: "日本語", og: "ja_JP" },
  { code: "ko", path: "ko", name: "한국어", og: "ko_KR" },
  { code: "pl", path: "pl", name: "Polski", og: "pl_PL" },
  { code: "ru", path: "ru", name: "Русский", og: "ru_RU" },
  { code: "sv", path: "sv", name: "Svenska", og: "sv_SE" },
];

// The legal pages and the 404 stay English, like most sites' legal pages: a translation
// that drifts from the English text would be a second, different set of terms.
const PAGES = [
  { id: "home", src: "home.html", path: "/", localized: true, title: "meta.homeTitle", description: "meta.homeDescription" },
  { id: "download", src: "download.html", path: "/download", localized: true, title: "meta.downloadTitle", description: "meta.downloadDescription" },
  { id: "donate", src: "donate.html", path: "/donate", localized: true, title: "donate.heading", description: "meta.donateDescription" },
  { id: "donate-paypal", src: "donate-paypal.html", path: "/donate/paypal", localized: true, title: "donate.button", description: "donate.paypalLede" },
  { id: "legal", src: "terms.html", path: "/terms", title: "RustCord terms of use", description: "The terms for using rustcord.app and the RustCord downloads offered on it." },
  { id: "legal", src: "privacy.html", path: "/privacy", title: "RustCord privacy notice", description: "What rustcord.app and the RustCord app collect, send and keep: no analytics, no tracking, no telemetry." },
  { id: "legal", src: "security.html", path: "/security", title: "RustCord security policy", description: "How to report a security problem in RustCord privately, and how to check that a download is genuine." },
  { id: "notfound", src: "404.html", path: "/404", title: "Page not found · RustCord", description: "This page doesn't exist on rustcord.app." },
];

const read = (...parts) => readFileSync(join(...parts), "utf8");

// ---------------------------------------------------------------- messages

function flatten(object, prefix = "", out = {}) {
  for (const [key, value] of Object.entries(object)) {
    const name = prefix ? `${prefix}.${key}` : key;
    if (typeof value === "string") out[name] = value;
    else flatten(value, name, out);
  }
  return out;
}

// What a translation must keep from the English string: its placeholders, its link
// targets and its bold markers.
function shape(text) {
  const placeholders = [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(",");
  const links = [...text.matchAll(/\]\((\w+)\)/g)].map((m) => m[1]).sort().join(",");
  const bold = (text.match(/\*\*/g) ?? []).length;
  return `${placeholders}|${links}|${bold}`;
}

function loadMessages() {
  const english = flatten(JSON.parse(read(SRC, "i18n", "en.json")));
  const problems = [];
  const all = {};
  for (const locale of LOCALES) {
    if (locale.code === "en") {
      all.en = english;
      continue;
    }
    const file = join(SRC, "i18n", `${locale.code}.json`);
    const own = existsSync(file) ? flatten(JSON.parse(readFileSync(file, "utf8"))) : {};
    const merged = {};
    for (const [key, text] of Object.entries(english)) {
      const translated = own[key];
      if (translated === undefined) problems.push(`${locale.code}: ${key} missing`);
      else if (shape(translated) !== shape(text)) problems.push(`${locale.code}: ${key} lost a placeholder, link or bold marker`);
      // A missing or broken string falls back to English rather than breaking the page.
      merged[key] = translated !== undefined && shape(translated) === shape(text) ? translated : text;
    }
    for (const key of Object.keys(own)) if (!(key in english)) problems.push(`${locale.code}: ${key} isn't in en.json`);
    all[locale.code] = merged;
  }
  return { all, problems };
}

// ---------------------------------------------------------------- rendering

const escapeHtml = (text) =>
  String(text).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");

function inline(text, values, links) {
  return escapeHtml(text)
    .replace(/\[([^\]]+)\]\((\w+)\)/g, (_, label, id) => {
      if (!(id in links)) throw new Error(`unknown link "${id}" in: ${text}`);
      return `<a href="${escapeHtml(links[id])}">${label}</a>`;
    })
    .replace(/\*\*(.+?)\*\*/g, "<b>$1</b>")
    .replace(/\{(\w+)\}/g, (match, name) => values[name] ?? match);
}

const plain = (text) => escapeHtml(text.replace(/\[([^\]]+)\]\(\w+\)/g, "$1").replaceAll("**", ""));

function localizedHref(locale, path) {
  if (!locale.path) return path;
  if (path === "/") return `/${locale.path}/`;
  if (path.startsWith("/#")) return `/${locale.path}/${path.slice(1)}`;
  return `/${locale.path}${path}`;
}

function render(template, context) {
  return template.replace(/\{\{(t|a|href|v|raw|asset):([^}]+)\}\}/g, (_, kind, arg) => {
    switch (kind) {
      case "t":
      case "a": {
        const text = context.messages[arg];
        if (text === undefined) throw new Error(`no message "${arg}"`);
        // (An attribute gets the build's version; its other placeholders are app.js's.)
        return kind === "t" ? inline(text, context.values, context.links) : plain(text).replaceAll("{version}", escapeHtml(context.vars.version));
      }
      case "href":
        return localizedHref(context.locale, arg);
      case "v":
        if (!(arg in context.vars)) throw new Error(`no value "${arg}"`);
        return escapeHtml(context.vars[arg]);
      case "raw":
        if (!(arg in context.raw)) throw new Error(`no HTML "${arg}"`);
        return context.raw[arg];
      case "asset":
        return `${arg}?v=${context.assets(arg)}`;
    }
  });
}

// ---------------------------------------------------------------- generated files

// The Beta icon: RustCord's logo with its orange swapped for a violet-to-blue gradient.
function betaIcon(logo) {
  const gradient =
    '<linearGradient id="rc-beta" x1="0" y1="0" x2="1" y2="1">' +
    '<stop offset="0" stop-color="#c49bff"/><stop offset="0.55" stop-color="#7b7bff"/><stop offset="1" stop-color="#4f8dff"/>' +
    "</linearGradient>";
  if (!logo.includes('fill="#f74c00"') || !logo.includes("<defs>")) throw new Error("favicon.svg changed: update betaIcon()");
  return logo.replace("<defs>", `<defs>${gradient}`).replaceAll('fill="#f74c00"', 'fill="url(#rc-beta)"');
}

// The night sky behind the Beta download header: soft violet and blue glows and a few
// hundred stars, from a fixed seed so every build draws the same sky.
function betaSky() {
  let seed = 20261220;
  const random = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
  const stars = [];
  for (let i = 0; i < 260; i++) {
    const x = (random() * 1600).toFixed(1);
    const y = (random() * 640).toFixed(1);
    const r = (0.35 + random() ** 3 * 1.4).toFixed(2);
    const opacity = (0.25 + random() * 0.65).toFixed(2);
    stars.push(`<circle cx="${x}" cy="${y}" r="${r}" opacity="${opacity}"/>`);
  }
  const bright = [];
  for (let i = 0; i < 9; i++) {
    bright.push(`<circle cx="${(random() * 1600).toFixed(0)}" cy="${(random() * 420).toFixed(0)}" r="${(5 + random() * 5).toFixed(1)}" fill="url(#glint)"/>`);
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1600 640" preserveAspectRatio="xMidYMid slice">
<defs>
<linearGradient id="night" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0d0b24"/><stop offset="0.6" stop-color="#110d26"/><stop offset="1" stop-color="#0c0b0a"/></linearGradient>
<radialGradient id="violet" cx="0.3" cy="0.28" r="0.42"><stop offset="0" stop-color="#7b4dff" stop-opacity="0.55"/><stop offset="1" stop-color="#7b4dff" stop-opacity="0"/></radialGradient>
<radialGradient id="blue" cx="0.74" cy="0.34" r="0.4"><stop offset="0" stop-color="#3f6dff" stop-opacity="0.45"/><stop offset="1" stop-color="#3f6dff" stop-opacity="0"/></radialGradient>
<radialGradient id="pink" cx="0.52" cy="0.78" r="0.36"><stop offset="0" stop-color="#c04ee0" stop-opacity="0.22"/><stop offset="1" stop-color="#c04ee0" stop-opacity="0"/></radialGradient>
<radialGradient id="glint"><stop offset="0" stop-color="#fff" stop-opacity="0.95"/><stop offset="0.18" stop-color="#e3dcff" stop-opacity="0.5"/><stop offset="1" stop-color="#b9b0ff" stop-opacity="0"/></radialGradient>
</defs>
<rect width="1600" height="640" fill="url(#night)"/>
<rect width="1600" height="640" fill="url(#violet)"/>
<rect width="1600" height="640" fill="url(#blue)"/>
<rect width="1600" height="640" fill="url(#pink)"/>
<g fill="#ece8ff">${stars.join("")}</g>
${bright.join("")}
</svg>
`;
}

function securityTxt() {
  const expires = new Date(Date.now() + 365 * 24 * 3600 * 1000);
  expires.setUTCHours(0, 0, 0, 0);
  return [
    `Contact: ${REPO_URL}/security/advisories/new`,
    `Expires: ${expires.toISOString()}`,
    "Preferred-Languages: en",
    `Policy: ${SITE}/security`,
    `Canonical: ${SITE}/.well-known/security.txt`,
    "",
  ].join("\n");
}

// /download/<os> is a Pages Function. When the account is past its daily Functions limit,
// Cloudflare serves static files in its place, so each one also exists as a page that
// sends the visitor to that file of the newest full release at build time.
function downloadFallback(os, release) {
  const url = assetUrl(os, release) ?? RELEASES_URL;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="robots" content="noindex">
<meta http-equiv="refresh" content="0; url=${url}">
<title>Downloading RustCord ${release.version}</title>
</head>
<body>
<p>Downloading RustCord ${release.version}. If nothing happens, <a href="${url}">download it here</a>, or see <a href="${RELEASES_URL}">every release</a>.</p>
</body>
</html>
`;
}

function sitemap() {
  const urls = [];
  for (const page of PAGES) {
    if (page.id === "notfound") continue;
    for (const locale of page.localized ? LOCALES : [LOCALES[0]]) {
      const loc = `${SITE}${localizedHref(locale, page.path)}`;
      const alternates = page.localized
        ? LOCALES.map((l) => `<xhtml:link rel="alternate" hreflang="${l.code}" href="${SITE}${localizedHref(l, page.path)}"/>`).join("")
        : "";
      urls.push(`<url><loc>${loc}</loc>${alternates}</url>`);
    }
  }
  return `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n${urls.join("\n")}\n</urlset>\n`;
}

// ---------------------------------------------------------------- data

async function loadData(offline) {
  const previous = join(DIST, "build.json");
  if (offline) {
    if (!existsSync(previous)) throw new Error("--offline needs a dist/build.json from an earlier build");
    return JSON.parse(readFileSync(previous, "utf8"));
  }
  const [channels, starCount] = await Promise.all([releases(), stars()]);
  const notes = await changelog(channels.beta.tag).catch((error) => error);
  let log = notes;
  if (log instanceof Error) {
    // Without the feed's notes, the last build's changelog is better than none.
    const last = existsSync(previous) ? JSON.parse(readFileSync(previous, "utf8")).changelog : null;
    console.log(`changelog from the feed failed (${log.message}): ${last ? "using the last build's" : "left out"}`);
    log = last ?? [];
  }
  return { releases: channels, stars: starCount.stars, verify: await verifyDetails(channels.stable), changelog: log };
}

// The donations, from Buy Me a Coffee when the build has its token, and as `paypal` the ones the
// live site has counted. Otherwise, or when one doesn't answer, the numbers the live site was
// built with. Null without any: the pages then ask for donations without any numbers. Never a
// reason for the build to fail.
async function loadDonations(offline, config) {
  const goal = goalOf(config);
  const previous = join(DIST, "donations.json");
  if (offline) return existsSync(previous) ? { ...JSON.parse(readFileSync(previous, "utf8")), goal } : null;
  const live = (path) =>
    fetch(`${SITE}${path}`, { signal: AbortSignal.timeout(10_000) })
      .then((response) => (response.ok ? response.json() : null))
      .catch(() => null);
  const [built, counted] = await Promise.all([live("/donations.json"), live("/api/paypal")]);
  const paypal = counted ?? built?.paypal;
  if (process.env.BMC_TOKEN) {
    try {
      return publicParts({ ...(await donations(process.env.BMC_TOKEN, config)), paypal }, config);
    } catch (error) {
      console.log(`donations: ${error.message}, using the live site's`);
    }
  }
  return built && publicParts({ ...built, goal, paypal }, config);
}

// The RustCord team's message, as the part of latest.json it makes: the one the Website workflow
// was started with (TEAM_MESSAGE), or the one that is up already, until it ends. The build fails
// for one that isn't genuine.
async function teamMessage(offline) {
  const now = Math.floor(Date.now() / 1000);
  const given = process.env.TEAM_MESSAGE ? JSON.parse(process.env.TEAM_MESSAGE) : null;
  if (given && !newestMessage([given], now)) throw new Error("TEAM_MESSAGE isn't signed with RustCord's message key, or has ended");
  const previous = join(DIST, "latest.json");
  const newestWith = (up) => newestMessage([given, up.message, up.invitation], now);
  if (offline) return newestWith(existsSync(previous) ? JSON.parse(readFileSync(previous, "utf8")) : {});
  for (let attempt = 1; ; attempt++) {
    try {
      const response = await fetch(`${SITE}/latest.json`, { signal: AbortSignal.timeout(10_000) });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      return newestWith(await response.json());
    } catch (error) {
      if (attempt < 3) continue;
      // (An hourly build can wait for the next one; a release's can't.)
      if (!given && process.env.GITHUB_EVENT_NAME === "schedule") throw error;
      console.log(`the message on the live site is left out: ${error.message}`);
      return newestMessage([given], now);
    }
  }
}

// The Windows setup's checksum and the commit its tag points at, for the home page's
// "gh release verify-asset" terminal. Null when GitHub can't say: the lines are left out.
async function verifyDetails(stable) {
  const headers = { "User-Agent": "rustcord-site-build" };
  const ok = (response) => (response.ok ? response : Promise.reject(new Error(`${response.status} ${response.url}`)));
  try {
    const [sum, commit] = await Promise.all([
      fetch(`${RELEASES_URL}/download/${stable.tag}/${stable.files.windows}.sha256`, { headers }).then(ok).then((r) => r.text()),
      fetch(`https://api.github.com/repos/${REPO}/commits/${stable.tag}`, { headers }).then(ok).then((r) => r.json()),
    ]);
    const digest = /^[0-9a-f]{64}\b/i.exec(sum.trim());
    if (!digest || !/^[0-9a-f]{40}$/.test(commit.sha)) throw new Error("unexpected checksum or commit");
    return { tag: stable.tag, digest: digest[0].toLowerCase(), commit: commit.sha };
  } catch (error) {
    console.log(`verify details for ${stable.tag} left out: ${error.message}`);
    return null;
  }
}

// The terminal's checksum lines, while they belong to the release shown (app.js hides
// them when a newer release replaces the build's numbers).
function verifyLines(stable, verify) {
  if (!verify || verify.tag !== stable.tag) return "";
  return (
    `<span data-build-only>Calculated digest for ${escapeHtml(stable.files.windows)}:\n` +
    `  sha256:${verify.digest.slice(0, 34)}…\n` +
    `Resolved tag ${escapeHtml(stable.tag)} to sha1:${verify.commit.slice(0, 12)}…\n</span>`
  );
}

// ---------------------------------------------------------------- changelog

const ARROW = '<svg class="arrow" width="13" height="13" aria-hidden="true"><use href="/icons.svg#arrow-ne"/></svg>';
const HIGHLIGHTS = 6;

// "💪 ARM64" → the emoji apart, so screen readers read the words only.
function highlight(heading) {
  const m = /^(\p{Extended_Pictographic}[\p{Extended_Pictographic}\u200d\ufe0f\u20e3]*)\s+(.+)$/u.exec(heading);
  return m ? `<span class="release-emoji" aria-hidden="true">${m[1]}</span>${escapeHtml(m[2])}` : escapeHtml(heading);
}

// The home page's changelog: the newest releases' summaries and section headings, from the
// releases feed at build time. The notes themselves are English on every page.
function changelogList(entries, locale, messages, latestTag) {
  if (!entries || !entries.length) return "";
  const dates = new Intl.DateTimeFormat(locale.code, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });
  const date = (iso) => (iso ? `<time datetime="${escapeHtml(iso)}">${escapeHtml(dates.format(new Date(iso)))}</time>` : "");
  const latest = `<span class="tag tag-latest">${plain(messages["home.changelogLatest"])}</span>`;
  const beta = `<span class="tag tag-beta">${plain(messages["download.beta"])}</span>`;
  const notes = `${plain(messages["home.changelogNotes"])} ${ARROW}`;
  const en = locale.code === "en" ? "" : ' lang="en"';
  const items = entries.map((entry) => {
    const kind = entry.prerelease ? "is-beta" : entry.tag === latestTag ? "is-latest" : "";
    const pill = entry.prerelease ? beta : entry.tag === latestTag ? latest : "";
    const shown = entry.headings.slice(0, HIGHLIGHTS).map((h) => `<li>${highlight(h)}</li>`);
    const more = entry.headings.length - HIGHLIGHTS;
    if (more > 0) shown.push(`<li class="release-more">${plain(messages["home.changelogMore"]).replace("{count}", String(more))}</li>`);
    return `<li class="${["release", kind, "reveal"].filter(Boolean).join(" ")}" data-release="${escapeHtml(entry.tag)}" data-published="${escapeHtml(entry.published ?? "")}">
            <div class="release-meta">${date(entry.published)}<code>${escapeHtml(entry.tag)}</code></div>
            <div class="release-body">
              <h3><span class="release-title">${escapeHtml(entry.title)}</span>${pill}</h3>
              ${entry.summary ? `<p class="release-summary"${en}>${escapeHtml(entry.summary)}</p>` : ""}
              ${shown.length ? `<ul class="release-tags"${en}>${shown.join("")}</ul>` : ""}
              <a class="text-link release-notes" href="${RELEASES_URL}/tag/${encodeURIComponent(entry.tag)}">${notes}</a>
            </div>
          </li>`;
  });
  // app.js adds a release published after the build from this, until the next build.
  const template = `<template id="release-template"><li class="release">
            <div class="release-meta"><time></time><code></code></div>
            <div class="release-body">
              <h3><span class="release-title"></span>${latest}${beta}</h3>
              <a class="text-link release-notes" href="${RELEASES_URL}">${notes}</a>
            </div>
          </li></template>`;
  const english = locale.code === "en" ? "" : `\n        <p class="footnote changelog-note reveal">${plain(messages["home.changelogEnglish"])}</p>`;
  return `<ol class="changelog" data-changelog>
          ${items.join("\n          ")}
        </ol>${english}
        ${template}`;
}

// ---------------------------------------------------------------- donations

const money = (locale, currency) => (amount) =>
  escapeHtml(
    new Intl.NumberFormat(locale.code, {
      style: "currency",
      currency,
      currencyDisplay: "narrowSymbol",
      minimumFractionDigits: Number.isInteger(amount) ? 0 : 2,
    }).format(amount),
  );

// donations.json's costs, each with where on the bar it starts and ends: donations cover them
// one after the other.
function placeCosts({ costs }) {
  let to = 0;
  return costs.map(({ id, amount, months = 1 }) => ({ id, amount, months, from: to, to: (to += amount * months) }));
}

// The tick of what's covered, and the ring of a cost with its tick: on the bar and in the list.
const TICK = '<path d="M-4.6.3-1.5 3.4 4.8-3.5"/>';
const COST_MARK = `<circle r="10"/>${TICK}`;

// "$42 of $1,375" and its bar, for the home page and the donate page. The bar is cut wherever a
// cost or a month of one ends. On the donate page a covered month also has a tick, and the end of
// each cost (with its last month) its mark. (All an SVG because the pages' security policy allows
// no style attributes.)
function donateMeter(given, costs, locale, messages, marked) {
  if (!given) return "";
  const amount = money(locale, given.currency);
  const at = (sum) => `${+((sum / given.goal) * 100).toFixed(4)}%`;
  const cuts = costs.flatMap(({ amount, months, from }) => Array.from({ length: months }, (_, month) => from + month * amount)).slice(1);
  const mark = (kind, x, from, to, inside) =>
    `<svg class="${kind}${costState(given.total, from, to)}" x="${at(x)}" y="50%" data-from="${from}" data-to="${to}">${inside}</svg>`;
  const months = costs.flatMap(({ amount, months, from }) =>
    Array.from({ length: months - 1 }, (_, month) => from + month * amount).map((start) => mark("goal-month", start + amount / 2, start, start + amount, TICK)),
  );
  const marks = costs.map(({ id, from, to }) =>
    mark(
      "goal-mark",
      to,
      from,
      to,
      `<g><title>${plain(messages[`donate.costs.${id}`])}</title><circle r="13"/><g class="cost-mark">${COST_MARK}</g></g>`,
    ),
  );
  return `<div class="goal"${marked ? ` data-count="${Number(given.count) || 0}"` : ""}>
          <p><strong>${amount(given.total)}</strong> <span>${plain(messages["donate.goal"]).replace("{goal}", amount(given.goal))}</span></p>
          <div class="goal-bar">
            <progress max="${given.goal}" value="${Math.min(given.total, given.goal)}" aria-label="${plain(messages["donate.barLabel"])}"></progress>
            <svg class="goal-marks" aria-hidden="true">${cuts.map((sum) => `<line x1="${at(sum)}" x2="${at(sum)}" y2="100%"/>`).join("")}${marked ? [...months, ...marks].join("") : ""}</svg>
          </div>
        </div>`;
}

// Covered, or the next one to be. app.js does the same when a donation comes in.
const costState = (total, from, to) => (total >= to ? " is-covered" : total >= from ? " is-next" : "");

// What the goal is made of: each cost, what it's for and how far donations have come with it.
function donateCosts(given, costs, locale, messages) {
  const text = (key) => plain(messages[`donate.costs.${key}`]);
  const amount = money(locale, given?.currency ?? "USD");
  const total = given?.total ?? NaN;
  const rows = costs.map(({ id, amount: each, months, from, to }) => {
    const open = months > 1 ? text("months").replace("{count}", String(months)) : text("left");
    let state = "";
    if (total >= to) state = text("covered");
    else if (given && months > 1) state = open.replace("{done}", String(Math.max(0, Math.floor((total - from) / each))));
    else if (total >= from) state = open.replace("{amount}", amount(to - total));
    return `<li class="cost${costState(total, from, to)}" data-from="${from}" data-to="${to}"${months > 1 ? ` data-month="${each}"` : ""} data-open="${open}">
            <svg class="cost-mark" viewBox="-11 -11 22 22" width="22" height="22" aria-hidden="true">${COST_MARK}</svg>
            <b>${text(id)}</b>
            <p>${text(`${id}Text`).replace("{amount}", amount(each))}</p>
            <span class="cost-state">${state}</span>
            <span class="cost-sum">${amount(to - from)}</span>
          </li>`;
  });
  return `<ol class="cost-list" role="list" data-covered="${text("covered")}">
          ${rows.join("\n          ")}
        </ol>`;
}

// The highest amounts and everyone's names, newest first.
function donateNames(given, locale, messages) {
  if (!given) return "";
  const text = (key) => plain(messages[`donate.${key}`]);
  if (!given.names.length && !given.unnamed) return `<p class="donate-unnamed">${text("empty")}</p>`;
  const amount = money(locale, given.currency);
  const name = (value) => `<bdi>${escapeHtml(value)}</bdi>`;
  const top = given.top.map((person) => `<li><b>${name(person.name)}</b> <span>${amount(person.amount)}</span></li>`);
  const names = given.names.map((value) => `<li>${name(value)}</li>`);
  // app.js puts newer donations into these, so what is still empty is there, but hidden.
  const unnamed = `<p class="donate-unnamed" data-text="${text("unnamed")}"${given.unnamed ? "" : " hidden"}>${text("unnamed").replace("{count}", String(given.unnamed))}</p>`;
  if (!names.length) return unnamed;
  return `<div class="donate-names rise d2">
        <section>
          <h2>${text("topTitle")}</h2>
          <ol class="donors-top">${top.join("")}</ol>
        </section>
        <section>
          <h2>${text("everyoneTitle")}</h2>
          <ul class="donors">${names.join("")}</ul>
          ${unnamed}
        </section>
      </div>`;
}

// ---------------------------------------------------------------- build

async function main() {
  const offline = process.argv.includes("--offline");
  const config = JSON.parse(read(ROOT, "donations.json"));
  const costs = placeCosts(config);
  const [data, given, message] = await Promise.all([loadData(offline), loadDonations(offline, config), teamMessage(offline)]);
  const { all, problems } = loadMessages();
  const everyone = given && withPayPal(given);

  rmSync(DIST, { recursive: true, force: true });
  mkdirSync(DIST, { recursive: true });
  cpSync(join(ROOT, "static"), DIST, { recursive: true });

  const logo = read(ROOT, "static", "favicon.svg");
  writeFileSync(join(DIST, "icon-beta.svg"), betaIcon(logo));
  writeFileSync(join(DIST, "beta-sky.svg"), betaSky());
  mkdirSync(join(DIST, ".well-known"), { recursive: true });
  writeFileSync(join(DIST, ".well-known", "security.txt"), securityTxt());
  writeFileSync(join(DIST, "sitemap.xml"), sitemap());
  writeFileSync(join(DIST, "build.json"), `${JSON.stringify(data, null, 2)}\n`);
  if (given) writeFileSync(join(DIST, "donations.json"), `${JSON.stringify(given)}\n`);
  // Every running RustCord reads this one every few minutes (apps/rustcord/src/updater.rs),
  // so it is a static file, not a Function, and holds nothing but the version numbers and the
  // team's message, if there is one. (RustCord reads 4 KB at most.)
  const newest = { stable: data.releases.stable.version, beta: data.releases.beta.version, ...message };
  writeFileSync(join(DIST, "latest.json"), `${JSON.stringify(newest)}\n`);
  mkdirSync(join(DIST, "download"), { recursive: true });
  for (const os of ["windows", "macos", "linux", "windows-arm64", "linux-arm64"]) {
    // The ARM64 files came with a beta: until a full release has them, the newest beta's.
    const release = assetUrl(os, data.releases.stable) ? data.releases.stable : data.releases.beta;
    writeFileSync(join(DIST, "download", `${os}.html`), downloadFallback(os, release));
  }

  const hashes = new Map();
  const assets = (path) => {
    if (!hashes.has(path)) hashes.set(path, createHash("sha256").update(readFileSync(join(DIST, path))).digest("hex").slice(0, 10));
    return hashes.get(path);
  };

  const layout = read(SRC, "layout.html");
  const stable = data.releases.stable;
  // The download page's ARM64 cards show when the full release has the files; until then
  // a line points to the beta that has them.
  const arm = Boolean(assetUrl("windows-arm64", stable));
  const betaArm = Boolean(assetUrl("windows-arm64", data.releases.beta));
  let written = 0;

  for (const page of PAGES) {
    const template = read(SRC, "pages", page.src);
    for (const locale of page.localized ? LOCALES : [LOCALES[0]]) {
      const messages = all[locale.code];
      const number = new Intl.NumberFormat(locale.code).format(data.stars);
      const href = (path) => localizedHref(locale, path);
      const links = {
        repo: REPO_URL,
        releases: RELEASES_URL,
        license: `${REPO_URL}/blob/main/LICENSE`,
        issues: `${REPO_URL}/issues`,
        translations: `${REPO_URL}/tree/main/apps/rustcord/i18n`,
        report: `${REPO_URL}/security/advisories/new`,
        connections: `${REPO_URL}#privacy`,
        aur: "https://aur.archlinux.org/packages/rustcord-bin",
        scoop: "https://scoop.sh",
        ghcli: "https://cli.github.com",
        discordTerms: "https://discord.com/terms",
        t3: "https://t3.codes",
        download: href("/download"),
        beta: `${href("/download")}?channel=beta`,
        terms: "/terms",
        privacy: "/privacy",
        security: "/security",
      };
      const systems = ["windows", "linux", "macos"]
        .map((os) => `<a href="${href("/download")}#${os}" data-also="${os}">${{ windows: "Windows", linux: "Linux", macos: "macOS" }[os]}</a>`)
        // The dots sit between the links, not in them, so they aren't underlined. app.js
        // removes the visitor's own system; CSS hides the dot that leaves at an end or doubled.
        .join(`<span class="also-sep" aria-hidden="true">·</span>`);
      const least = money(locale, "USD")(LEAST);
      const values = {
        least,
        version: `<span data-version>${stable.version}</span>`,
        stars: `<b data-stars>${number}</b>`,
        systems: `<span class="also-list">${systems}</span>`,
      };
      const title = page.localized ? messages[page.title] : page.title;
      const description = page.localized ? messages[page.description].replace("{least}", least) : page.description;
      const canonical = `${SITE}${href(page.path === "/404" ? "/" : page.path)}`;

      const languageMenu = page.localized
        ? `<details class="lang">
          <summary class="lang-trigger nav-link" aria-label="${plain(messages["nav.language"])}">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 010 18M12 3a14 14 0 000 18"/></svg>
            <span class="lang-current">${escapeHtml(locale.name)}</span>
            <svg class="lang-chevron" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>
          </summary>
          <ul class="lang-menu">${LOCALES.map(
            (l) =>
              `<li><a href="${localizedHref(l, page.path)}" hreflang="${l.code}" lang="${l.code}"${l === locale ? ' aria-current="true"' : ""}>${escapeHtml(l.name)}${
                l === locale
                  ? '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 12l5 5L20 6"/></svg>'
                  : ""
              }</a></li>`,
          ).join("")}</ul>
        </details>`
        : "";

      const alternates = page.localized
        ? [
            ...LOCALES.map((l) => `<link rel="alternate" hreflang="${l.code}" href="${SITE}${localizedHref(l, page.path)}">`),
            `<link rel="alternate" hreflang="x-default" href="${SITE}${page.path}">`,
          ].join("\n  ")
        : "";

      const context = {
        locale,
        messages,
        values,
        links,
        assets,
        vars: {
          lang: locale.code,
          page: page.id,
          title,
          description,
          canonical,
          ogLocale: locale.og,
          ogDescription: messages["meta.ogDescription"],
          version: stable.version,
          tag: stable.tag,
          releases: JSON.stringify(data.releases),
          stars: String(data.stars),
          fileWindows: stable.files.windows,
          fileLinux: stable.files.linux,
          fileMacos: stable.files.macos,
          urlWindows: assetUrl("windows", stable),
          urlMacos: assetUrl("macos", stable),
        },
        raw: {
          languageMenu,
          alternates,
          verifyDetails: verifyLines(stable, data.verify),
          changelog: page.id === "home" ? changelogList(data.changelog, locale, messages, stable.tag) : "",
          donateMeter: donateMeter(everyone, costs, locale, messages, page.id === "donate"),
          donateCosts: page.id === "donate" ? donateCosts(everyone, costs, locale, messages) : "",
          donateNames: page.id === "donate" ? donateNames(everyone, locale, messages) : "",
          donateNote: everyone && (everyone.names.length || !everyone.unnamed) ? `<p>${inline(messages["donate.names"], values, links)}</p>` : "",
          armHidden: arm ? "" : " hidden",
          armNoteHidden: !arm && betaArm ? "" : " hidden",
          content: "",
        },
      };
      context.raw.content = render(template, context);
      // Every icon's link gets the file's version too, so a new icon is there at once.
      const html = render(layout, context).replaceAll('"/icons.svg#', `"/icons.svg?v=${assets("/icons.svg")}#`);

      const out = page.path === "/" ? "index.html" : `${page.path.slice(1)}.html`;
      const target = join(DIST, locale.path, out);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, html);
      written++;
    }
  }

  const files = readdirSync(DIST, { recursive: true }).length;
  console.log(`built ${written} pages (${files} files) for ${stable.tag}, beta ${data.releases.beta.tag}, ${data.stars} stars, ${(data.changelog ?? []).length} releases in the changelog, donations ${given ? "shown" : "without numbers"}${offline ? " (offline)" : ""}`);
  if (problems.length) {
    console.log(`${problems.length} translation problems (English used instead):`);
    for (const problem of problems.slice(0, 40)) console.log(`  ${problem}`);
  }
}

main().catch((error) => {
  console.error(error.message);
  process.exit(1);
});
