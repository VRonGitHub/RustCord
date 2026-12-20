// The newest full release and the newest beta, for the version numbers and file names
// on the pages.
import { releases } from "../../lib/github.js";
import { json } from "../../lib/respond.js";

export async function onRequestGet() {
  try {
    return json(await releases(), 300);
  } catch {
    return json({ error: "unavailable" }, 0, 503);
  }
}
