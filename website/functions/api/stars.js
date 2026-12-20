// RustCord's GitHub star count, for the counter in the navigation bar.
import { stars } from "../../lib/github.js";
import { json } from "../../lib/respond.js";

export async function onRequestGet() {
  try {
    return json(await stars(), 300);
  } catch {
    return json({ error: "unavailable" }, 0, 503);
  }
}
