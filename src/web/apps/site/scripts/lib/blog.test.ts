import { describe, expect, test } from "vite-plus/test";
import {
  blogMarkdown,
  blogPostingLd,
  FEED_PATH,
  isPost,
  localPosts,
  postScreenshot,
  postDate,
  postEyebrow,
  rfc822,
  rssFeed,
} from "./blog.ts";

describe("blog", () => {
  test("a post is a page one level under /blog/", () => {
    expect(isPost("/blog/e-invoicing/")).toBe(true);
    expect(isPost("/blog/")).toBe(false);
    expect(isPost("/blog/a/b/")).toBe(false);
    expect(isPost("/docs/a/")).toBe(false);
  });

  test("archive cards prefer the named screenshot, then the first screenshot without diagrams", () => {
    const body =
      '<img src="/blog/a/diagram-flow.png"><img src="/blog/a/form.png"><img src="/blog/a/other.png">';
    expect(postScreenshot(body)).toBe("/blog/a/form.png");
    expect(postScreenshot(body, "/pictures/apps/crm.png")).toBe("/pictures/apps/crm.png");
    expect(postScreenshot("Text only")).toBeUndefined();
  });

  test("a post needs a real date", () => {
    expect(postDate({ date: "2026-11-25" }, "f.md")).toBe("2026-11-25");
    expect(() => postDate({}, "f.md")).toThrow("f.md");
    expect(() => postDate({ date: "25.11.2026" }, "f.md")).toThrow();
    expect(() => postDate({ date: "2026-13-40" }, "f.md")).toThrow();
  });

  test("the index lists the newest post first", () => {
    const md = blogMarkdown([
      { path: "/blog/old/", title: "Old", description: "a", date: "2026-01-01" },
      { path: "/blog/new/", title: "New", description: "b", date: "2026-11-25", author: "X" },
    ]);
    expect(md.indexOf("[New]")).toBeLessThan(md.indexOf("[Old]"));
    expect(md).toContain("2026-11-25 · X");
    expect(postEyebrow({ date: "2026-01-01" })).toBe("2026-01-01");
  });

  test("a language lists a translated post by its own title, the others by the English one", () => {
    const posts = [
      { path: "/blog/a/", title: "A", description: "a", date: "2026-11-25" },
      { path: "/blog/b/", title: "B", description: "b", date: "2026-11-24" },
    ];
    const de = localPosts(posts, (p) =>
      p === "/blog/a/"
        ? { title: "A auf Deutsch", description: "a de", date: "2026-11-25" }
        : undefined,
    );
    expect(de[0]).toEqual({
      path: "/blog/a/",
      title: "A auf Deutsch",
      description: "a de",
      date: "2026-11-25",
    });
    expect(de[1]).toBe(posts[1]);
  });

  test("an empty blog says so", () => {
    expect(blogMarkdown([])).toBe("No posts yet.");
  });
});

describe("blog feed and structured data", () => {
  const posts = [
    { path: "/blog/old/", title: "Old", description: "a", date: "2026-01-01" },
    { path: "/blog/new/", title: "New & <now>", description: "b", date: "2026-12-06", author: "X" },
  ];
  const site = { url: "https://obop.dev", title: "obop blog", description: "d" };

  test("the feed lists the newest post first, escaped, with its RFC 822 date", () => {
    const feed = rssFeed(posts, site);
    expect(feed.indexOf("New &amp; &lt;now&gt;")).toBeLessThan(feed.indexOf("<title>Old"));
    expect(feed).toContain("<link>https://obop.dev/blog/new/</link>");
    expect(feed).toContain("<pubDate>Sun, 06 Dec 2026 00:00:00 GMT</pubDate>");
    expect(feed).toContain("<dc:creator>X</dc:creator>");
    expect(feed).toContain(`href="https://obop.dev${FEED_PATH}" rel="self"`);
  });

  test("the feed holds no build time, so a redeploy leaves it unchanged", () => {
    expect(rssFeed(posts, site)).toContain("<lastBuildDate>Sun, 06 Dec 2026 00:00:00 GMT");
    expect(rssFeed([], site)).not.toContain("lastBuildDate");
    expect(rfc822("2026-01-01")).toBe("Thu, 01 Jan 2026 00:00:00 GMT");
  });

  test("a post is a BlogPosting by its author, part of the blog", () => {
    const ld = blogPostingLd({
      url: "https://obop.dev/blog/new/",
      title: "New",
      description: "b",
      date: "2026-12-06",
      author: "X",
      lang: "en",
      siteUrl: "https://obop.dev",
    }) as Record<string, unknown>;
    expect(ld["@type"]).toBe("BlogPosting");
    expect(ld["datePublished"]).toBe("2026-12-06");
    expect(ld["author"]).toEqual({ "@type": "Person", name: "X" });
    expect(ld["isPartOf"]).toEqual({ "@type": "Blog", "@id": "https://obop.dev/blog/#blog" });
    const anon = blogPostingLd({
      url: "u",
      title: "t",
      description: "d",
      date: "2026-01-01",
      lang: "en",
      siteUrl: "https://obop.dev",
    }) as Record<string, unknown>;
    expect(anon["author"]).toBeUndefined();
  });
});
