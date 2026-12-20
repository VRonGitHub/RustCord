// JSON answers for the Functions. Their responses don't get the headers in _headers,
// so the ones that matter are set here.
export function json(body, maxAge, status = 200) {
  return Response.json(body, {
    status,
    headers: {
      "Cache-Control": maxAge > 0 ? `public, max-age=${maxAge}` : "no-store",
      "X-Content-Type-Options": "nosniff",
    },
  });
}
