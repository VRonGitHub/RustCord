// What the site needs from GitHub: the newest releases and the star count.
//
// Releases come from the public releases feed, not the REST API: the API's
// unauthenticated limit (60 an hour) is shared by every site on Cloudflare's
// addresses. Each isolate keeps the last answer for a few minutes, and keeps
// serving it if GitHub can't be reached.
//
// The feed also lists a version whose tag exists but whose release isn't published yet,
// which for RustCord is the half hour to two hours its builds take. Its files answer 404
// until then, so a version only counts once its installer is there.

export const REPO = "VRonGitHub/RustCord";
export const REPO_URL = `https://github.com/${REPO}`;
export const RELEASES_URL = `${REPO_URL}/releases`;

const FEED_URL = `${RELEASES_URL}.atom`;
const API_URL = `https://api.github.com/repos/${REPO}`;
const HEADERS = { "User-Agent": "rustcord-site" };
const FRESH_MS = 5 * 60 * 1000;
// On Cloudflare, good answers are also kept in the edge cache for 5 minutes, so a new
// isolate rarely has to ask GitHub. (Outside Workers, fetch ignores this.)
const EDGE = { cacheTtlByStatus: { "200-299": 300, "300-599": 0 } };

// v0.4.51 or v0.4.51-beta.1; nothing else is offered for download.
const TAG = /^v(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/;

/** A release tag's parts, or null for a tag the site doesn't offer. */
export function parseTag(tag) {
  const m = TAG.exec(tag);
  if (!m) return null;
  // A beta sorts below the release it leads up to: 0.4.51-beta.1 < 0.4.51.
  const order = [Number(m[1]), Number(m[2]), Number(m[3]), m[4] === undefined ? Infinity : Number(m[4])];
  return { tag, version: tag.slice(1), prerelease: m[4] !== undefined, order };
}

function isNewer(a, b) {
  for (let i = 0; i < a.order.length; i++) {
    if (a.order[i] !== b.order[i]) return a.order[i] > b.order[i];
  }
  return false;
}

// The first release with ARM64 downloads for Windows and Linux: 0.4.53 Beta 1.
const ARM64_SINCE = { order: [0, 4, 53, 1] };

/** File names of a version's downloads, by system (the ARM64 ones only from 0.4.53 Beta 1). */
export function files(version) {
  const names = {
    windows: `RustCordSetup-${version}.exe`,
    linux: `RustCord-${version}-linux-x86_64.tar.gz`,
    macos: `RustCord-${version}-macos-universal.dmg`,
  };
  const release = parseTag(`v${version}`);
  if (release && !isNewer(ARM64_SINCE, release)) {
    names["windows-arm64"] = `RustCordSetup-${version}-arm64.exe`;
    names["linux-arm64"] = `RustCord-${version}-linux-aarch64.tar.gz`;
  }
  return names;
}

/** The download URL of a release's file for `os`, or null when the release has no such file. */
export function assetUrl(os, release) {
  const names = files(release.version);
  if (!Object.hasOwn(names, os)) return null;
  return `${RELEASES_URL}/download/${release.tag}/${names[os]}`;
}

/** The releases in the feed GitHub publishes at releases.atom. */
export function parseFeed(xml) {
  const found = [];
  for (const entry of xml.split("<entry>").slice(1)) {
    const link = /href="https:\/\/github\.com\/VRonGitHub\/RustCord\/releases\/tag\/([^"]+)"/.exec(entry);
    const updated = /<updated>([^<]+)<\/updated>/.exec(entry);
    const release = link && parseTag(decodeURIComponent(link[1]));
    if (release) found.push({ ...release, published: updated ? updated[1] : null });
  }
  return found;
}

/** Whether a release's files can be downloaded: GitHub redirects to them, or answers 404. */
async function isPublished(release, fetchImpl) {
  const response = await fetchImpl(assetUrl("windows", release), {
    method: "HEAD",
    headers: HEADERS,
    redirect: "manual",
    // A release that is out stays out: other isolates needn't ask for 5 minutes.
    cf: { cacheTtlByStatus: { "200-299": 0, "300-399": 300, "400-599": 0 } },
  });
  if (response.status === 404) return false;
  if (response.status >= 300 && response.status < 400) return true;
  throw new Error(`${release.tag}'s installer answered ${response.status}`);
}

/**
 * The two channels: `stable` is the newest full release, `beta` the newest release of
 * any kind, the way RustCord's "Get beta updates" picks one. With no beta newer than the
 * full release, both are the full release. `published` says whether a release is out.
 */
export async function channels(found, published) {
  const newestFirst = [...found].sort((a, b) => (isNewer(a, b) ? -1 : isNewer(b, a) ? 1 : 0));
  let newest = null;
  for (const release of newestFirst) {
    // Asked one at a time, and only those that can be an answer: that's the first one,
    // except while a version is being built.
    if (newest && release.prerelease) continue;
    if (!(await published(release))) continue;
    newest ??= release;
    if (release.prerelease) continue;
    const describe = ({ tag, version, prerelease, published }) => ({ tag, version, prerelease, published, files: files(version) });
    return { stable: describe(release), beta: describe(newest) };
  }
  return null;
}

function memo(load) {
  let last = null;
  return async (fetchImpl = fetch) => {
    if (last && Date.now() - last.at < FRESH_MS) return last.value;
    try {
      const value = await load(fetchImpl);
      last = { at: Date.now(), value };
      return value;
    } catch (error) {
      if (last) return last.value;
      throw error;
    }
  };
}

export const releases = memo(async (fetchImpl) => {
  try {
    const response = await fetchImpl(FEED_URL, { headers: HEADERS, cf: EDGE });
    if (!response.ok) throw new Error(`releases feed answered ${response.status}`);
    const value = await channels(parseFeed(await response.text()), (release) => isPublished(release, fetchImpl));
    if (!value) throw new Error("no release in the releases feed");
    return value;
  } catch (error) {
    // Without the feed, releases/latest still redirects to the newest full release.
    const latest = await fetchImpl(`${RELEASES_URL}/latest`, { headers: HEADERS, redirect: "manual" });
    const tag = /\/releases\/tag\/([^/?#]+)$/.exec(latest.headers.get("location") || "");
    const release = tag && parseTag(decodeURIComponent(tag[1]));
    if (!release || release.prerelease) throw error;
    return channels([{ ...release, published: null }], () => true);
  }
});

// ---------------------------------------------------------------- changelog

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", "#39": "'" };
const unescapeXml = (text) =>
  text.replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (match, name) => {
    if (name[0] === "#") return String.fromCodePoint(name[1] === "x" || name[1] === "X" ? parseInt(name.slice(2), 16) : Number(name.slice(1)));
    return ENTITIES[name] ?? match;
  });
const text = (html) => unescapeXml(html.replace(/<[^>]+>/g, "")).replace(/\s+/g, " ").trim();

// Headings every release has that say nothing about what changed.
const BOILERPLATE = /^(same as before|check your download)$/i;

/**
 * What the home page's changelog shows of one release's notes: a sentence on what it
 * brings and the headings of its sections ("💪 ARM64", "🪟 Pop Out a call").
 */
function noteHighlights(html) {
  // The notes open with GitHub alerts (the beta warning, the donation tip): not about the release.
  const body = html.replace(/<div class="markdown-alert[\s\S]*?<\/div>/g, "");
  const intro = /^\s*<p>([\s\S]*?)<\/p>/.exec(body.replace(/^[\s\S]*?(?=<p>|<h2>)/, ""));
  let summary = null;
  // Only an opening paragraph about RustCord is a summary ("RustCord 0.4.52 brings …"),
  // not a thank-you line or the start of a list.
  if (intro && /^RustCord\b/.test(text(intro[1]))) {
    const first = text(intro[1]).split(/(?<=[.!?])\s+(?=[A-Z])/)[0];
    const brings = /^RustCord \d+\.\d+\.\d+(?: Beta \d+)? brings (.+)$/.exec(first);
    summary = brings ? brings[1][0].toUpperCase() + brings[1].slice(1) : first;
  }
  // A section of changes has a list; the download and donation sections at the end of
  // full releases are paragraphs only.
  const parts = body.split(/<h2>((?:(?!<\/h2>)[\s\S])*)<\/h2>/);
  const headings = [];
  for (let i = 1; i < parts.length; i += 2) {
    const heading = text(parts[i]).replace(/\s*\(New\)$/, "");
    if (heading && parts[i + 1].includes("<li>") && !BOILERPLATE.test(heading.replace(/^\P{L}+/u, ""))) headings.push(heading);
  }
  return { summary, headings };
}

/**
 * The newest releases for the changelog, newest first, up to the tag `newest`: what the
 * feed has after it isn't published yet. A beta is left out once its full release is out:
 * the full release's notes cover it.
 */
export function parseChangelog(xml, newest, limit = 4) {
  const entries = [];
  for (const entry of xml.split("<entry>").slice(1)) {
    const link = /href="https:\/\/github\.com\/VRonGitHub\/RustCord\/releases\/tag\/([^"]+)"/.exec(entry);
    const release = link && parseTag(decodeURIComponent(link[1]));
    if (!release || isNewer(release, parseTag(newest))) continue;
    const updated = /<updated>([^<]+)<\/updated>/.exec(entry);
    const title = /<title>([\s\S]*?)<\/title>/.exec(entry);
    const content = /<content type="html">([\s\S]*?)<\/content>/.exec(entry);
    entries.push({
      ...release,
      published: updated ? updated[1] : null,
      title: title ? unescapeXml(title[1]).replace(/^RustCord\s+/, "") : release.version,
      ...noteHighlights(content ? unescapeXml(content[1]) : ""),
    });
  }
  const full = new Set(entries.filter((e) => !e.prerelease).map((e) => e.order.slice(0, 3).join(".")));
  return entries
    .filter((e) => !e.prerelease || !full.has(e.order.slice(0, 3).join(".")))
    .sort((a, b) => (isNewer(a, b) ? -1 : isNewer(b, a) ? 1 : 0))
    .slice(0, limit)
    .map(({ order, ...rest }) => rest);
}

/** The changelog from the releases feed, for the build, up to the tag `newest`. */
export async function changelog(newest, fetchImpl = fetch) {
  const response = await fetchImpl(FEED_URL, { headers: HEADERS });
  if (!response.ok) throw new Error(`releases feed answered ${response.status}`);
  return parseChangelog(await response.text(), newest);
}

const count = (value) => (Number.isInteger(value) && value >= 0 ? value : null);

/** `{ stars, current }`: `current` is false for a number that may be some hours old. */
export const stars = memo(async (fetchImpl) => {
  const response = await fetchImpl(API_URL, { headers: { ...HEADERS, Accept: "application/vnd.github+json" }, cf: EDGE });
  const exact = response.ok ? count((await response.json()).stargazers_count) : null;
  if (exact !== null) return { stars: exact, current: true };
  // Rate limited: ungh.cc, a public cache of GitHub's API, has the number from a few hours
  // ago. (The repository page only shows it rounded, as "1.2k".)
  const fallback = await fetchImpl(`https://ungh.cc/repos/${REPO}`, { headers: HEADERS, cf: EDGE });
  const older = fallback.ok ? count((await fallback.json()).repo?.stars) : null;
  if (older === null) throw new Error(`GitHub answered ${response.status} for the star count`);
  return { stars: older, current: false };
});
