// What the site needs from GitHub: the newest releases and the star count.
//
// Releases come from the public releases feed, not the REST API: the API's
// unauthenticated limit (60 an hour) is shared by every site on Cloudflare's
// addresses. Each isolate keeps the last answer for a few minutes, and keeps
// serving it if GitHub can't be reached.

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

/** File names of a version's downloads, by system. */
export function files(version) {
  return {
    windows: `RustCordSetup-${version}.exe`,
    linux: `RustCord-${version}-linux-x86_64.tar.gz`,
    macos: `RustCord-${version}-macos-universal.dmg`,
  };
}

/** The download URL of a release's file for `os`, or null for an unknown system. */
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

/**
 * The two channels: `stable` is the newest full release, `beta` the newest release of
 * any kind, the way RustCord's "Get beta updates" picks one. With no beta newer than the
 * full release, both are the full release.
 */
export function channels(found) {
  let stable = null;
  let newest = null;
  for (const release of found) {
    if (!release.prerelease && (!stable || isNewer(release, stable))) stable = release;
    if (!newest || isNewer(release, newest)) newest = release;
  }
  if (!stable) return null;
  const describe = ({ tag, version, prerelease, published }) => ({ tag, version, prerelease, published, files: files(version) });
  return { stable: describe(stable), beta: describe(newest) };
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
    const value = channels(parseFeed(await response.text()));
    if (!value) throw new Error("no release in the releases feed");
    return value;
  } catch (error) {
    // Without the feed, releases/latest still redirects to the newest full release.
    const latest = await fetchImpl(`${RELEASES_URL}/latest`, { headers: HEADERS, redirect: "manual" });
    const tag = /\/releases\/tag\/([^/?#]+)$/.exec(latest.headers.get("location") || "");
    const release = tag && parseTag(decodeURIComponent(tag[1]));
    if (!release || release.prerelease) throw error;
    return channels([{ ...release, published: null }]);
  }
});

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
