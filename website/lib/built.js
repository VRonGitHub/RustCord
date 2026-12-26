// The releases this copy of the site was built with (build.json, next to the pages).
// Every release deploys the site again, so they are the newest ones as a rule. The
// Functions use them when GitHub doesn't answer: it turns away some of the requests that
// come from Cloudflare's addresses, a few in every hundred.
export async function builtReleases(env, url) {
  const response = await env.ASSETS.fetch(new URL("/build.json", url));
  if (!response.ok) throw new Error(`build.json answered ${response.status}`);
  return (await response.json()).releases;
}
