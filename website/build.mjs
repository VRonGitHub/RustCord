// Builds the site into dist/: every page in every language, from src/ and static/.
//
//   node build.mjs            fetch the newest release and the star count from GitHub
//   node build.mjs --offline  use the numbers from the last build (dist/build.json)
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
import { RELEASES_URL, REPO_URL, releases, stars } from "./lib/github.js";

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
  { id: "legal", src: "terms.html", path: "/terms", title: "RustCord terms of use", description: "The terms for using rustcord.app and the RustCord downloads offered on it." },
  { id: "legal", src: "privacy.html", path: "/privacy", title: "RustCord privacy notice", description: "What rustcord.app and the RustCord app collect, send and keep: no analytics, no cookies, no telemetry." },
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
        return kind === "t" ? inline(text, context.values, context.links) : plain(text);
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
  return { releases: channels, stars: starCount.stars };
}

// ---------------------------------------------------------------- build

async function main() {
  const offline = process.argv.includes("--offline");
  const data = await loadData(offline);
  const { all, problems } = loadMessages();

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

  const hashes = new Map();
  const assets = (path) => {
    if (!hashes.has(path)) hashes.set(path, createHash("sha256").update(readFileSync(join(DIST, path))).digest("hex").slice(0, 10));
    return hashes.get(path);
  };

  const layout = read(SRC, "layout.html");
  const stable = data.releases.stable;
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
        report: `${REPO_URL}/security/advisories/new`,
        connections: `${REPO_URL}#privacy`,
        aur: "https://aur.archlinux.org/packages/rustcord-bin",
        scoop: "https://scoop.sh",
        ghcli: "https://cli.github.com",
        discordTerms: "https://discord.com/terms",
        t3: "https://t3.codes",
        download: href("/download"),
        terms: "/terms",
        privacy: "/privacy",
        security: "/security",
      };
      const systems = ["windows", "linux", "macos"]
        .map((os) => `<a href="${href("/download")}#${os}" data-also="${os}">${{ windows: "Windows", linux: "Linux", macos: "macOS" }[os]}</a>`)
        .join("");
      const values = {
        version: `<span data-version>${stable.version}</span>`,
        stars: `<b data-stars>${number}</b>`,
        systems: `<span class="also-list">${systems}</span>`,
      };
      const title = page.localized ? messages[page.title] : page.title;
      const description = page.localized ? messages[page.description] : page.description;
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
        },
        raw: { languageMenu, alternates, content: "" },
      };
      context.raw.content = render(template, context);
      const html = render(layout, context);

      const out = page.path === "/" ? "index.html" : `${page.path.slice(1)}.html`;
      const target = join(DIST, locale.path, out);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, html);
      written++;
    }
  }

  const files = readdirSync(DIST, { recursive: true }).length;
  console.log(`built ${written} pages (${files} files) for ${stable.tag}, beta ${data.releases.beta.tag}, ${data.stars} stars${offline ? " (offline)" : ""}`);
  if (problems.length) {
    console.log(`${problems.length} translation problems (English used instead):`);
    for (const problem of problems.slice(0, 40)) console.log(`  ${problem}`);
  }
}

main().catch((error) => {
  console.error(error.message);
  process.exit(1);
});
