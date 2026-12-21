// /download/windows, /download/linux and /download/macos (and /download/windows-arm64 and
// /download/linux-arm64) send the visitor to that file of the newest release on GitHub
// (?channel=beta: the newest beta, if there is a newer one), or to the releases page if
// GitHub can't be reached or the release has no such file.
import { RELEASES_URL, assetUrl, releases } from "../../lib/github.js";

export async function onRequestGet({ params, request }) {
  const channel = new URL(request.url).searchParams.get("channel") === "beta" ? "beta" : "stable";
  let target = RELEASES_URL;
  try {
    target = assetUrl(params.os, (await releases())[channel]) ?? RELEASES_URL;
  } catch {
    // GitHub unreachable: the releases page still lists every file.
  }
  return new Response(null, { status: 302, headers: { Location: target, "Cache-Control": "no-store" } });
}
