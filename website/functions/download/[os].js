// /download/windows, /download/linux and /download/macos (and /download/windows-arm64 and
// /download/linux-arm64) send the visitor to that file of the newest release on GitHub
// (?channel=beta: the newest beta, if there is a newer one). When GitHub can't say what
// that is, they get the file of the release the site was built with. Only a name that no
// release has a file for goes to the releases page.
import { builtReleases } from "../../lib/built.js";
import { RELEASES_URL, assetUrl, releases } from "../../lib/github.js";

async function target({ env, params, request }) {
  const channel = new URL(request.url).searchParams.get("channel") === "beta" ? "beta" : "stable";
  for (const load of [releases, () => builtReleases(env, request.url)]) {
    try {
      const url = assetUrl(params.os, (await load())[channel]);
      if (url) return url;
    } catch {
      // The next one, or the releases page, which lists every file.
    }
  }
  return RELEASES_URL;
}

async function redirect(context) {
  return new Response(null, { status: 302, headers: { Location: await target(context), "Cache-Control": "no-store" } });
}

export const onRequestGet = redirect;
// Download managers ask with HEAD first. Without this they'd get the static stand-in, a
// page, and save that instead of the file.
export const onRequestHead = redirect;
