#!/usr/bin/env node
// Checks the daily blog pipeline. Plain Node, no dependencies (run it with `node src/daily/check.mjs`).
//
//   node src/daily/check.mjs topics                      topics.json is well formed, ids unique, source paths exist,
//                                                    state.json only names known topics
//   node src/daily/check.mjs post <slug|file> [...]      one or more posts: front matter, description, words, links, images, video
//   node src/daily/check.mjs post <slug> --online        also request every external link and the video (HEAD, then GET)
//   node src/daily/check.mjs built [--dist DIR]          after a build: each post is in dist, the index, the feed and the sitemap
//
// Exit status 0 when everything passes, 1 otherwise. The numbers are the ones in daily/README.md.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const SITE = join(ROOT, "src/web/apps/site");
const BLOG = join(SITE, "content/en/blog");
const PUBLIC = join(SITE, "public");
const LIMITS = { wordsMin: 1100, wordsMax: 1600, linksMin: 15, imagesMin: 3, descMax: 165, descMin: 100 };

const errors = [];
const fail = (m) => errors.push(m);

const frontMatter = (src) => {
  const m = /^---\n([\s\S]*?)\n---\n/.exec(src);
  if (!m) return { fm: {}, body: src };
  const fm = {};
  for (const line of m[1].split("\n")) {
    const k = /^([A-Za-z_]+):\s*(.*)$/.exec(line);
    if (k) fm[k[1]] = k[2].replace(/^"(.*)"$/, "$1");
  }
  return { fm, body: src.slice(m[0].length) };
};

/** Words of the prose: code fences, HTML tags and link targets are not words. */
export function countWords(body) {
  const text = body
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, " ")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[#>*_`|-]+/g, " ");
  return text.split(/\s+/).filter((w) => /[\p{L}\p{N}]/u.test(w)).length;
}

const linksOf = (body) => {
  const noCode = body.replace(/```[\s\S]*?```/g, " ");
  const out = [];
  for (const m of noCode.matchAll(/(?<!!)\[[^\]]+\]\(([^)\s]+)\)/g)) out.push(m[1]);
  for (const m of noCode.matchAll(/<a\s[^>]*href="([^"]+)"/g)) out.push(m[1]);
  return out;
};

const pngSize = (file) => {
  const b = readFileSync(file);
  if (b.length > 24 && b.readUInt32BE(0) === 0x89504e47) return { w: b.readUInt32BE(16), h: b.readUInt32BE(20) };
  if (b[0] === 0xff && b[1] === 0xd8) {
    let i = 2;
    while (i < b.length) {
      if (b[i] !== 0xff) return null;
      const t = b[i + 1];
      const len = b.readUInt16BE(i + 2);
      if (t >= 0xc0 && t <= 0xc3) return { h: b.readUInt16BE(i + 5), w: b.readUInt16BE(i + 7) };
      i += 2 + len;
    }
  }
  return null;
};

const attr = (tag, name) => new RegExp(`\\s${name}="([^"]*)"`).exec(tag)?.[1];

const postFile = (arg) => (arg.endsWith(".md") ? resolve(arg) : join(BLOG, `${arg}.md`));

const internalExists = (href, slugs) => {
  const path = href.split("#")[0].split("?")[0];
  if (path === "" || path === "/") return true;
  if (/^\/blog\/[^/]+\/$/.test(path)) return slugs.has(path.split("/")[2]);
  const content = join(SITE, "content/en", path.replace(/\/$/, ""));
  return (
    existsSync(`${content}.md`) ||
    existsSync(join(content, "index.md")) ||
    /^\/(apps|pricing|roadmap|changelog|platform|marketplace|about|security|docs|brand|blog|contact|privacy|terms)(\/|$)/.test(path) ||
    existsSync(join(PUBLIC, path))
  );
};

async function reachable(url) {
  for (const method of ["HEAD", "GET"]) {
    try {
      const r = await fetch(url, { method, redirect: "follow", headers: { "user-agent": "obop-daily-check" }, signal: AbortSignal.timeout(20000) });
      if (r.ok) return true;
    } catch {
      /* try the next method */
    }
  }
  return false;
}

async function checkPost(arg, online) {
  const file = postFile(arg);
  const slug = file.split("/").pop().replace(/\.md$/, "");
  const tag = `[${slug}]`;
  if (!existsSync(file)) return fail(`${tag} ${file} does not exist`);
  const { fm, body } = frontMatter(readFileSync(file, "utf8"));
  const slugs = new Set(readdirSync(BLOG).filter((f) => f.endsWith(".md") && f !== "index.md").map((f) => f.replace(/\.md$/, "")));

  if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(slug)) fail(`${tag} slug must be lower-case words joined by hyphens`);
  if (!fm.title) fail(`${tag} title is missing`);
  else if (fm.title.length > 90) fail(`${tag} title is ${fm.title.length} characters; keep it under 90`);
  if (!fm.description) fail(`${tag} description is missing`);
  else if (fm.description.length > LIMITS.descMax) fail(`${tag} description is ${fm.description.length} characters; the limit is ${LIMITS.descMax}`);
  else if (fm.description.length < LIMITS.descMin) fail(`${tag} description is ${fm.description.length} characters; write at least ${LIMITS.descMin}`);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(fm.date ?? "") || Number.isNaN(Date.parse(`${fm.date}T00:00:00Z`))) fail(`${tag} date must be YYYY-MM-DD`);
  if (/^# /m.test(body.replace(/```[\s\S]*?```/g, ""))) fail(`${tag} the body has an H1; the title is the H1`);
  if (/[\u{1F300}-\u{1FAFF}☀-➿]/u.test(body)) fail(`${tag} the body has an emoji`);

  const words = countWords(body);
  if (words < LIMITS.wordsMin || words > LIMITS.wordsMax) fail(`${tag} ${words} words; the range is ${LIMITS.wordsMin} to ${LIMITS.wordsMax}`);

  const links = linksOf(body).filter((h) => !h.startsWith("#") && !h.startsWith("mailto:"));
  const distinct = new Set(links);
  if (distinct.size < LIMITS.linksMin) fail(`${tag} ${distinct.size} distinct links; at least ${LIMITS.linksMin} are needed`);
  for (const h of distinct) {
    if (h.startsWith("/")) {
      if (!internalExists(h, slugs)) fail(`${tag} internal link does not resolve: ${h}`);
    } else if (!/^https:\/\//.test(h)) fail(`${tag} link is neither https nor a site path: ${h}`);
  }

  const imgs = [...body.matchAll(/<img\b[^>]*>/g)].map((m) => m[0]);
  for (const m of body.matchAll(/!\[[^\]]*\]\([^)]*\)/g)) fail(`${tag} use <img> with width and height, not Markdown image syntax: ${m[0].slice(0, 60)}`);
  if (imgs.length < LIMITS.imagesMin) fail(`${tag} ${imgs.length} images; at least ${LIMITS.imagesMin} are needed`);
  for (const tagText of imgs) {
    const src = attr(tagText, "src");
    const alt = attr(tagText, "alt");
    const w = Number(attr(tagText, "width"));
    const h = Number(attr(tagText, "height"));
    if (!src) { fail(`${tag} an <img> has no src`); continue; }
    if (!alt || alt.trim().length < 15) fail(`${tag} ${src}: alt text is missing or too short (say what the picture shows and whether it is a screenshot or a diagram)`);
    if (!src.startsWith(`/blog/${slug}/`)) fail(`${tag} ${src}: images live in web/apps/site/public/blog/${slug}/`);
    const f = join(PUBLIC, src);
    if (!existsSync(f)) { fail(`${tag} ${src}: file not found under public/`); continue; }
    const size = pngSize(f);
    if (!size) { fail(`${tag} ${src}: not a readable PNG or JPEG`); continue; }
    if (!w || !h) fail(`${tag} ${src}: width and height attributes are required`);
    else if (Math.abs(w / h - size.w / size.h) > 0.01) fail(`${tag} ${src}: width/height ${w}x${h} do not keep the file's proportions (${size.w}x${size.h})`);
    if (!/max-width:\s*100%/.test(tagText) || !/height:\s*auto/.test(tagText)) fail(`${tag} ${src}: style="max-width:100%;height:auto" is required so the proportions are kept on a phone`);
  }

  const video = [...distinct].find((h) => /^https:\/\/(www\.)?(youtube\.com\/watch|youtu\.be\/|vimeo\.com\/|[a-z0-9-]+\.[a-z]+\/.*\.(mp4|webm))/i.test(h));
  if (!video) fail(`${tag} no video link (YouTube, Vimeo or a direct file) in the body`);

  if (online) {
    for (const h of distinct) if (h.startsWith("https://") && !(await reachable(h))) fail(`${tag} link does not answer 200: ${h}`);
    if (video && /youtu/.test(video)) {
      try {
        const r = await fetch(`https://www.youtube.com/oembed?format=json&url=${encodeURIComponent(video)}`, { signal: AbortSignal.timeout(20000) });
        if (!r.ok) fail(`${tag} oEmbed refused the video (${r.status}): ${video}`);
      } catch (e) {
        fail(`${tag} oEmbed failed for ${video}: ${e.message}`);
      }
    }
  }
  console.log(`${tag} ${words} words, ${distinct.size} links, ${imgs.length} images, description ${fm.description?.length ?? 0}`);
}

function checkTopics() {
  const topics = JSON.parse(readFileSync(join(ROOT, "daily/topics.json"), "utf8")).topics;
  const state = JSON.parse(readFileSync(join(ROOT, "daily/state.json"), "utf8"));
  const ids = new Set();
  if (topics.length < 24) fail(`topics.json has ${topics.length} topics; at least 24`);
  for (const t of topics) {
    if (!t.id || !t.angle || !Array.isArray(t.sources) || t.sources.length === 0) fail(`topic ${t.id ?? "?"} needs id, angle and sources`);
    if (ids.has(t.id)) fail(`duplicate topic id ${t.id}`);
    ids.add(t.id);
    for (const s of t.sources ?? []) if (!existsSync(join(ROOT, s))) fail(`topic ${t.id}: source ${s} does not exist`);
  }
  for (const [id, u] of Object.entries(state.used ?? {})) {
    if (!ids.has(id)) fail(`state.json names an unknown topic ${id}`);
    if (!/^\d{4}-\d{2}-\d{2}$/.test(u.date ?? "")) fail(`state.json: ${id} needs a date`);
    else if (!existsSync(join(BLOG, `${u.slug}.md`))) fail(`state.json: ${id} names the post ${u.slug}, which does not exist`);
  }
  const free = topics.filter((t) => !state.used?.[t.id]).length;
  console.log(`topics: ${topics.length}, used ${topics.length - free}, free ${free}`);
}

async function checkBuilt(dist) {
  const slugs = readdirSync(BLOG).filter((f) => f.endsWith(".md") && f !== "index.md").map((f) => f.replace(/\.md$/, ""));
  const read = (p) => (existsSync(join(dist, p)) ? readFileSync(join(dist, p), "utf8") : "");
  // The blog index is paginated: page 1 is /blog/, the rest are /blog/page/<n>/.
  const pages = existsSync(join(dist, "blog/page")) ? readdirSync(join(dist, "blog/page")).filter((f) => /^\d+$/.test(f)) : [];
  const index = ["blog/index.html", ...pages.map((n) => `blog/page/${n}/index.html`)].map(read).join("\n");
  const feed = read("blog/feed.xml");
  const sitemap = readdirSync(dist).filter((f) => /^sitemap.*\.xml$/.test(f)).map((f) => read(f)).join("\n");
  for (const s of slugs) {
    if (!existsSync(join(dist, "blog", s, "index.html"))) fail(`[${s}] not built`);
    if (!index.includes(`/blog/${s}/`)) fail(`[${s}] missing from /blog/`);
    if (!feed.includes(`/blog/${s}/`)) fail(`[${s}] missing from the feed`);
    if (!sitemap.includes(`/blog/${s}/`)) fail(`[${s}] missing from the sitemap`);
  }
  console.log(`built: ${slugs.length} posts checked in ${dist}`);
}

const [cmd, ...rest] = process.argv.slice(2);
const online = rest.includes("--online");
const args = rest.filter((a) => !a.startsWith("--"));
if (cmd === "topics") checkTopics();
else if (cmd === "post" && args.length) for (const a of args) await checkPost(a, online);
else if (cmd === "built") {
  const i = rest.indexOf("--dist");
  await checkBuilt(i >= 0 ? resolve(rest[i + 1]) : join(SITE, "dist"));
} else {
  console.error("usage: node src/daily/check.mjs topics | post <slug|file>... [--online] | built [--dist DIR]");
  process.exit(2);
}
if (errors.length) {
  for (const e of errors) console.error(`FAIL ${e}`);
  process.exit(1);
}
console.log("ok");
