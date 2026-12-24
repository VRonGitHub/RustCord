// The newest full release and the newest beta, for the version numbers and file names
// on the pages; those of the build when GitHub doesn't answer.
import { builtReleases } from "../../lib/built.js";
import { releases } from "../../lib/github.js";
import { json } from "../../lib/respond.js";

export async function onRequestGet({ env, request }) {
  try {
    return json(await releases(), 300);
  } catch {
    try {
      return json(await builtReleases(env, request.url), 60);
    } catch {
      return json({ error: "unavailable" }, 0, 503);
    }
  }
}
