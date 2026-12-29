// The website only includes the first-party beacon when explicitly built for it.
export function observation(raw: string | undefined) {
  if (!raw) return null;
  const u = new URL(raw);
  const id = /^\/hooks\/observe\/([a-zA-Z0-9_-]+)$/.exec(u.pathname)?.[1];
  if (!id || u.protocol !== "https:" || u.search || u.hash || u.username || u.password)
    throw new Error("OBOP_SITE_OBSERVATION must be the HTTPS observation endpoint of a source");
  return { id, origin: u.origin };
}
export const collector = observation(process.env["OBOP_SITE_OBSERVATION"]);

export function collectionNotice(body: string) {
  if (!collector) return body;
  const original =
    "The pages of this website set **no cookies** and use no analytics, advertising or third-party scripts, fonts or images.";
  if (!body.includes(original))
    throw new Error("Review the website privacy notice before enabling observations");
  return body.replace(
    original,
    `These pages set **no cookies**. A script sends a page view count to ${collector.origin} on each page load. It sends no page address, referrer or visitor identifier. The receiving server processes the network address for delivery. The report covers the last 90 days. We use no advertising or third-party scripts, fonts or images.`,
  );
}
