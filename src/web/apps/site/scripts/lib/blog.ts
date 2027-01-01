/**
 * The blog: one Markdown file per post under content/en/blog/ (the index is content/en/blog/index.md).
 * A post's front matter needs `date` (YYYY-MM-DD) besides `title` and `description`; `author` is
 * optional. The index lists the posts newest first through the token %%blog%%. The English posts
 * are also published as an RSS feed (`/blog/feed.xml`, `rssFeed`) and carry BlogPosting structured
 * data (`blogPostingLd`).
 */

export interface Post {
  /** "/blog/e-invoicing-for-germany-and-sweden/" */
  path: string;
  title: string;
  description: string;
  date: string;
  author?: string;
  screenshot?: string;
}

/** Use a post's first product screenshot, skipping illustrations. Text-only posts can name one. */
export function postScreenshot(body: string, cover?: string): string | undefined {
  if (cover) return cover;
  for (const [, src] of body.matchAll(/<img\b[^>]*?\bsrc="(\/blog\/[^"]+)"/g)) {
    if (src && !src.includes("/diagram-")) return src;
  }
  return undefined;
}

const DATE = /^\d{4}-\d{2}-\d{2}$/;

export const isPost = (path: string) => /^\/blog\/[^/]+\/$/.test(path);

/** Checks a post's date; throws with the file name so the build says which post is wrong. */
export function postDate(fm: Record<string, string>, file: string): string {
  const d = fm["date"];
  if (!d || !DATE.test(d) || Number.isNaN(Date.parse(`${d}T00:00:00Z`)))
    throw new Error(`${file}: a blog post needs date: YYYY-MM-DD`);
  return d;
}

/** The line above a post's title: its date, and its author when there is one. */
export const postEyebrow = (p: Pick<Post, "date" | "author">) =>
  p.author ? `${p.date} · ${p.author}` : p.date;

/**
 * The posts as one language lists them: a translated post's own title and description, the
 * English ones where the post is not translated. The date and author always come from English.
 */
export const localPosts = (
  posts: Post[],
  own: (path: string) => Record<string, string> | undefined,
): Post[] =>
  posts.map((p) => {
    const fm = own(p.path);
    return fm
      ? { ...p, title: fm["title"] ?? p.title, description: fm["description"] ?? p.description }
      : p;
  });

export const postsPerPage = 7;
export const archivePath = (page: number) => (page === 1 ? "/blog/" : `/blog/page/${page}/`);
export const newestFirst = (a: Post, b: Post) =>
  b.date.localeCompare(a.date) || a.title.localeCompare(b.title);

/** Markdown for the index: newest first, ties by title. */
export function blogMarkdown(posts: Post[]): string {
  if (posts.length === 0) return "No posts yet.";
  return [...posts]
    .sort(newestFirst)
    .map((p) => `### [${p.title}](${p.path})\n\n${postEyebrow(p)}\n\n${p.description}`)
    .join("\n\n");
}

/** The feed's address, linked from every page's head and from llms.txt. */
export const FEED_PATH = "/blog/feed.xml";

const xml = (s: string) =>
  s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** A post's date as RSS wants it (RFC 822), at midnight UTC: "Sun, 06 Dec 2026 00:00:00 GMT". */
export function rfc822(date: string): string {
  const d = new Date(`${date}T00:00:00Z`);
  const dd = String(d.getUTCDate()).padStart(2, "0");
  return `${DAYS[d.getUTCDay()]}, ${dd} ${MONTHS[d.getUTCMonth()]} ${d.getUTCFullYear()} 00:00:00 GMT`;
}

/**
 * The RSS 2.0 feed of the English posts, newest first. It holds no build time: the channel's date
 * is the newest post's, so a redeploy without a new post leaves the file unchanged.
 */
export function rssFeed(
  posts: Post[],
  site: { url: string; title: string; description: string },
): string {
  const sorted = [...posts].sort(
    (a, b) => b.date.localeCompare(a.date) || a.title.localeCompare(b.title),
  );
  const items = sorted.map((p) => {
    const link = `${site.url}${p.path}`;
    return [
      "    <item>",
      `      <title>${xml(p.title)}</title>`,
      `      <link>${xml(link)}</link>`,
      `      <guid isPermaLink="true">${xml(link)}</guid>`,
      `      <description>${xml(p.description)}</description>`,
      `      <pubDate>${rfc822(p.date)}</pubDate>`,
      ...(p.author ? [`      <dc:creator>${xml(p.author)}</dc:creator>`] : []),
      "    </item>",
    ].join("\n");
  });
  const newest = sorted[0]?.date;
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom" xmlns:dc="http://purl.org/dc/elements/1.1/">',
    "  <channel>",
    `    <title>${xml(site.title)}</title>`,
    `    <link>${xml(`${site.url}/blog/`)}</link>`,
    `    <description>${xml(site.description)}</description>`,
    "    <language>en</language>",
    `    <atom:link href="${xml(`${site.url}${FEED_PATH}`)}" rel="self" type="application/rss+xml"/>`,
    ...(newest ? [`    <lastBuildDate>${rfc822(newest)}</lastBuildDate>`] : []),
    ...items,
    "  </channel>",
    "</rss>",
    "",
  ].join("\n");
}

/** Structured data for one post: a BlogPosting by its author, published by obop. */
export function blogPostingLd(p: {
  url: string;
  title: string;
  description: string;
  date: string;
  author?: string;
  lang: string;
  siteUrl: string;
  /** The post's social card, for search engines that show an image beside an article. */
  image?: string;
}): object {
  return {
    "@context": "https://schema.org",
    "@type": "BlogPosting",
    headline: p.title,
    description: p.description,
    datePublished: p.date,
    ...(p.image ? { image: p.image } : {}),
    inLanguage: p.lang,
    url: p.url,
    mainEntityOfPage: p.url,
    ...(p.author ? { author: { "@type": "Person", name: p.author } } : {}),
    publisher: { "@type": "Organization", name: "obop", url: `${p.siteUrl}/` },
    isPartOf: { "@type": "Blog", "@id": `${p.siteUrl}/blog/#blog` },
  };
}
