// Builds .src (the VitePress source tree) and .generated (data for the theme and the post-build step)
// from: content/<locale>/**.md (authored), i18n/<locale>.ts (strings), packages/*.toml (apps),
// docs/MODULES.md (single source of the manifest reference) and git log (changelog).
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, relative } from "node:path";
import { logoSvg } from "@obop/ui/static";
import { DOCS_NAV } from "../data/docs-nav.ts";
import { DEFAULT_LOCALE, LOCALES, messages, type Locale, type Messages } from "../i18n/index.ts";
import { appMirror, developerBody } from "./lib/app-page.ts";
import { appView } from "./lib/app-view.ts";
import { appName, loadApps, type App } from "./lib/apps.ts";
import {
  archivePath,
  postsPerPage,
  newestFirst,
  blogMarkdown,
  isPost,
  localPosts,
  postScreenshot,
  postDate,
  postEyebrow,
  type Post,
} from "./lib/blog.ts";
import { changelogMarkdown, loadChangelog } from "./lib/changelog.ts";
import { industries } from "./lib/industries.ts";
import { isMain } from "./lib/main.ts";
import { appsIndexMirror, bookingLink, homeMirror, pricingMirror } from "./lib/mirror.ts";
import { mockupMirror } from "./lib/mockup.ts";
import {
  CORE_VERSION,
  GEN,
  GITHUB,
  REPO_ROOT,
  SIGN_UP,
  SITE_ROOT,
  SITE_URL,
  SRC,
  WORKSPACE,
} from "./lib/paths.ts";
import { slugify } from "./lib/slug.ts";
import { collector, collectionNotice } from "./lib/observation.ts";

export interface PageRecord {
  locale: Locale;
  /** Path without locale prefix: "/docs/agents/". */
  path: string;
  url: string;
  mdUrl: string;
  title: string;
  seoTitle: string;
  description: string;
  section: string;
  fallback: boolean;
  alternates: { lang: string; url: string }[];
  headings: string[];
  text: string;
  /** A blog post's date (YYYY-MM-DD) and author, for the feed and llms.txt; other pages have none. */
  date?: string;
  author?: string;
}

interface Raw {
  fm: Record<string, string>;
  body: string;
  file: string;
}

const prefixOf = (l: Locale) => (l === DEFAULT_LOCALE ? "" : `/${l}`);

function parseFm(src: string, file: string): Raw {
  const m = /^---\n([\s\S]*?)\n---\n?([\s\S]*)$/.exec(src);
  if (!m) throw new Error(`${file}: missing front matter`);
  const fm: Record<string, string> = {};
  for (const line of m[1]!.split("\n")) {
    const kv = /^([A-Za-z][\w-]*):\s*(.*)$/.exec(line);
    if (!kv) continue;
    let v = kv[2]!.trim();
    if (/^".*"$/.test(v)) v = JSON.parse(v) as string;
    else if (/^'.*'$/.test(v)) v = v.slice(1, -1);
    fm[kv[1]!] = v;
  }
  if (!fm["title"] || !fm["description"])
    throw new Error(`${file}: title and description are required`);
  return { fm, body: m[2]!.replace(/^\n+/, ""), file };
}

function walk(dir: string): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? walk(p) : p.endsWith(".md") ? [p] : [];
  });
}

/** content/en/docs/getting-started.md -> /docs/getting-started/ ; .../index.md -> directory. */
function pathOf(rel: string): string {
  const p = rel.replace(/\.md$/, "").replace(/(^|\/)index$/, "");
  return p ? `/${p}/` : "/";
}

function yaml(fm: Record<string, unknown>): string {
  return `---\n${Object.entries(fm)
    .filter(([, v]) => v !== undefined)
    .map(([k, v]) => `${k}: ${JSON.stringify(v)}`)
    .join("\n")}\n---\n\n`;
}

function plain(md: string): string {
  return md
    .replace(/```[\s\S]*?```/g, (b) => b.replace(/```\w*/g, ""))
    .replace(/<[^>]+>/g, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/[*_`|>]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function headingsOf(md: string): string[] {
  return [...md.matchAll(/^#{2,3}\s+(.+)$/gm)].map((h) => h[1]!.replace(/[`*]/g, ""));
}

function ghLink(href: string): string {
  const clean = href.replace(/^(\.\.\/)+/, "").replace(/^\.\//, "");
  return `${GITHUB}/blob/main/docs/${clean}`;
}

/** The manifest reference is docs/MODULES.md, included at build time (single source). */
function moduleGuide(): string {
  const src = readFileSync(join(REPO_ROOT, "docs/MODULES.md"), "utf8");
  return src
    .replace(/^# .*\n+/, "")
    .replace(
      /\]\((?!https?:|#|\/)([^)]+?\.md[^)]*)\)/g,
      (_m, href: string) => `](${ghLink(href)})`,
    );
}

const TOKENS: Record<string, (apps: App[], posts: Post[]) => string> = {
  catalog: (apps) => {
    const rows = apps
      .filter((a) => !a.builtin)
      .map(
        (a) =>
          `| [${a.name}](/apps/${a.slug}/) | \`${a.id}\` | ${a.version} | ${a.description.replace(/\|/g, "\\|")} |`,
      );
    return ["| App | Package id | Version | Description |", "|---|---|---|---|", ...rows].join(
      "\n",
    );
  },
  changelog: () => {
    const { entries } = loadChangelog();
    return changelogMarkdown(entries);
  },
  moduleguide: () => moduleGuide(),
  blog: (_apps, posts) => blogMarkdown(posts),
};

function expandTokens(body: string, apps: App[], posts: Post[]): string {
  return body.replace(/^%%(\w+)%%$/gm, (_m, name: string) => {
    const fn = TOKENS[name];
    if (!fn) throw new Error(`unknown token %%${name}%%`);
    return fn(apps, posts);
  });
}

const NON_PAGE = /^\/(app|community|status|openapi)(\/|$)|\.[a-z0-9]+$|^\/\.well-known/;

/**
 * Site-absolute links of a translated language: prefixed with the locale when the target page is
 * translated, the English address when it is not. A fallback page is a copy of the English text whose
 * canonical URL is the English page, so nothing links it (search engines would count each as a
 * duplicate). Works on links written with the prefix already too (the generated app pages).
 */
function localize(md: string, prefix: string, translated: Set<string>): string {
  if (!prefix) return md;
  const fix = (link: string) => {
    const p = link.startsWith(`${prefix}/`) ? link.slice(prefix.length) : link;
    const bare = p.split(/[#?]/)[0]!;
    if (NON_PAGE.test(bare)) return link;
    return translated.has(bare.endsWith("/") ? bare : `${bare}/`) ? `${prefix}${p}` : p;
  };
  return md
    .replace(/\]\((\/[^)\s]*)\)/g, (_m, p: string) => `](${fix(p)})`)
    .replace(/href="(\/[^"]*)"/g, (_m, p: string) => `href="${fix(p)}"`);
}

function rm(p: string) {
  rmSync(p, { recursive: true, force: true });
}
function write(file: string, content: string) {
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, content);
}

export function assemble(): PageRecord[] {
  rm(SRC);
  rm(GEN);
  mkdirSync(SRC, { recursive: true });
  mkdirSync(GEN, { recursive: true });
  const apps = loadApps();

  // 1. Authored pages per locale.
  const authored = new Map<Locale, Map<string, Raw>>();
  for (const l of LOCALES) {
    const dir = join(SITE_ROOT, "content", l);
    const map = new Map<string, Raw>();
    for (const f of walk(dir)) {
      const rel = relative(dir, f).split("\\").join("/");
      map.set(pathOf(rel), {
        ...parseFm(readFileSync(f, "utf8"), f),
        file: `src/web/apps/site/content/${l}/${rel}`,
      });
    }
    authored.set(l, map);
  }
  const en = authored.get("en")!;
  const posts: Post[] = [...en]
    .filter(([path]) => isPost(path))
    .map(([path, raw]) => ({
      path,
      title: raw.fm["title"]!,
      description: raw.fm["description"]!,
      screenshot: postScreenshot(raw.body, raw.fm["screenshot"]),
      date: postDate(raw.fm, raw.file),
      author: raw.fm["author"],
    }));

  const archivePages = Array.from(
    { length: Math.max(1, Math.ceil(posts.length / postsPerPage)) },
    (_, i) => archivePath(i + 1),
  );
  const generatedPaths = [
    ...archivePages,
    "/",
    "/apps/",
    "/pricing/",
    "/search/",
    ...apps.map((a) => `/apps/${a.slug}/`),
  ];
  // The pages each language really has: the generated ones and the authored translations.
  const translated = new Map<Locale, Set<string>>(
    LOCALES.map((l) => [l, new Set([...generatedPaths, ...authored.get(l)!.keys()])]),
  );
  for (const g of DOCS_NAV)
    for (const p of g.pages) if (!en.has(p)) throw new Error(`docs nav page missing: ${p}`);
  for (const l of LOCALES) {
    for (const p of authored.get(l)!.keys())
      if (!en.has(p)) throw new Error(`${l}: ${p} has no English source`);
  }

  const records: PageRecord[] = [];
  const out: { rec: PageRecord; fm: Record<string, unknown>; body: string; mirror: string }[] = [];

  const add = (
    locale: Locale,
    path: string,
    p: {
      title: string;
      seoTitle?: string;
      description: string;
      layout: string;
      section: string;
      body: string;
      mirror?: string;
      /** The text the search index keeps; the start of the mirror when not given. */
      searchText?: string;
      fallback?: boolean;
      extra?: Record<string, unknown>;
      editPath: string;
    },
  ) => {
    const prefix = prefixOf(locale);
    const url = `${prefix}${path}`;
    const links = (md: string) => localize(md, prefix, translated.get(locale)!);
    const body = links(p.body);
    const mirrorBody = links(p.mirror ?? p.body);
    const rec: PageRecord = {
      locale,
      path,
      url,
      mdUrl: path === "/" ? `${prefix}/index.md` : `${prefix}${path.slice(0, -1)}.md`,
      title: p.title,
      seoTitle: p.seoTitle ?? p.title,
      description: p.description,
      section: p.section,
      fallback: p.fallback ?? false,
      alternates: [],
      headings: headingsOf(mirrorBody),
      text: p.searchText ?? plain(mirrorBody).slice(0, 4000),
      ...(typeof p.extra?.["date"] === "string" ? { date: p.extra["date"] } : {}),
      ...(typeof p.extra?.["author"] === "string" ? { author: p.extra["author"] } : {}),
    };
    records.push(rec);
    out.push({
      rec,
      fm: {
        title: p.title,
        seoTitle: p.seoTitle,
        description: p.description,
        layout: p.layout,
        locale,
        pagePath: path,
        section: p.section,
        fallback: p.fallback ?? false,
        editPath: p.editPath,
        ...p.extra,
      },
      body,
      mirror: mirrorBody,
    });
  };

  for (const locale of LOCALES) {
    const m: Messages = messages[locale];
    const prefix = prefixOf(locale);

    // 2. Generated pages (always translated: strings come from i18n/<locale>.ts).
    add(locale, "/", {
      title: m.tagline,
      seoTitle: m.discovery.homeTitle,
      description: m.description,
      layout: "home",
      section: "home",
      body: "",
      mirror: homeMirror(m, prefix, apps, SIGN_UP),
      editPath: `web/apps/site/i18n/${locale}.ts`,
    });
    add(locale, "/apps/", {
      title: m.apps.title,
      description: m.apps.description,
      layout: "apps-index",
      section: "apps",
      body: "",
      mirror: appsIndexMirror(m, prefix, apps, locale),
      editPath: `web/apps/site/i18n/${locale}.ts`,
    });
    add(locale, "/pricing/", {
      title: m.pricing.title,
      description: m.pricing.description,
      layout: "pricing",
      section: "pricing",
      body: "",
      extra: { lead: m.pricing.lead },
      mirror: pricingMirror(m),
      editPath: `web/apps/site/i18n/${locale}.ts`,
    });
    add(locale, "/search/", {
      title: m.search.title,
      description: m.search.description,
      layout: "search",
      section: "search",
      // A results page: a search engine has nothing to index on it.
      extra: { noindex: true },
      body: "",
      mirror: m.search.description,
      editPath: `web/apps/site/i18n/${locale}.ts`,
    });
    for (const app of apps) {
      const tagline = m.apps.taglines[app.id] ?? app.tagline;
      const name = appName(app, locale);
      const mirror = appMirror(app, locale, m, prefix, apps, SIGN_UP);
      // Search keeps the start of the plain layer and the start of the technical part, so a word
      // that only the technical tables use (a field, a group) still finds the app.
      const cut = mirror.indexOf(`
## ${m.apps.store.developers}
`);
      if (cut < 0)
        throw new Error(`${locale} /apps/${app.slug}/: the copy has no "For developers" part`);
      add(locale, `/apps/${app.slug}/`, {
        title: name,
        seoTitle: app.id === "crm" ? m.discovery.crmTitle : `${name}: ${tagline}`,
        description:
          app.id === "crm"
            ? m.discovery.description
            : locale === "en"
              ? `${tagline}. ${app.purpose.split(". ")[0]!.replace(/\.$/, "")}.`
              : `${tagline}. ${m.apps.store.appMeta}`,
        layout: "app",
        section: "apps",
        body: developerBody(app, locale, m, false, prefix, apps),
        mirror,
        searchText: `${plain(mirror.slice(0, cut)).slice(0, 2500)} ${plain(mirror.slice(cut)).slice(0, 2500)}`,
        editPath: app.builtin
          ? `src/web/apps/site/data/builtin/${app.id}.toml`
          : `src/${app.source}`,
        extra: {
          appId: app.id,
          appSlug: app.slug,
          category: app.category,
          builtin: app.builtin,
          version: app.version,
          license: app.meta.license,
          requiresCore: app.meta.requiresCore,
          tagline,
          lead: tagline,
          purpose: app.purpose,
          purposeId: slugify(m.apps.h.purpose),
          view: appView(app, m, apps, locale),
        },
      });
    }

    // 3. Authored pages: translated when present, otherwise the English text as a fallback.
    const listed = localPosts(posts, (path) => authored.get(locale)!.get(path)?.fm);
    for (const [path, en0] of en) {
      const own = authored.get(locale)!.get(path);
      const raw = own ?? en0;
      const fallback = !own;
      if (path === "/blog/") {
        const sorted = [...listed].sort(newestFirst);
        const intro = raw.body.replace("%%blog%%", "").trim();
        const all = sorted.map((p) => ({ ...p, english: !authored.get(locale)!.has(p.path) }));
        write(
          join(SRC, "public", "site", `posts-${locale}.json`),
          JSON.stringify(all.map((p) => ({ ...p, path: p.english ? p.path : prefix + p.path }))),
        );
        archivePages.forEach((url, i) => {
          const slice = all.slice(i * postsPerPage, (i + 1) * postsPerPage);
          const title = raw.fm["title"]!;
          const nav = archivePages
            .map((link, n) => (n === i ? String(n + 1) : `[${n + 1}](${link})`))
            .join(" · ");
          add(locale, url, {
            title,
            seoTitle: i ? `${title} · ${i + 1}` : title,
            description: raw.fm["description"]!,
            layout: "blog",
            section: "page",
            body: intro,
            mirror: [intro, blogMarkdown(slice), nav].join("\n\n"),
            editPath: raw.file,
            fallback,
            extra: {
              lead: raw.fm["lead"],
              eyebrow: raw.fm["eyebrow"],
              archive: slice,
              archivePage: i + 1,
              archivePages,
              postCount: all.length,
            },
          });
        });
        continue;
      }
      const body = expandTokens(
        path === "/privacy/" && locale === "en" ? collectionNotice(raw.body) : raw.body,
        apps,
        listed,
      );
      const post = posts.find((p) => p.path === path);
      const isDoc = path.startsWith("/docs/");
      const guide = path === "/docs/reference/module-manifest/";
      add(locale, path, {
        title: raw.fm["title"]!,
        seoTitle: raw.fm["seoTitle"],
        description: raw.fm["description"]!,
        layout: raw.fm["layout"] ?? (isDoc ? "doc" : "page"),
        section: raw.fm["section"] ?? (isDoc ? "docs" : "page"),
        body,
        // A design preview is HTML on the page and one line in the Markdown copy.
        mirror: mockupMirror(body).replace("<BookingLink />", bookingLink(m.pricing)),
        fallback,
        editPath: guide ? "docs/MODULES.md" : raw.file,
        extra: {
          lead: raw.fm["lead"],
          // A post's date (and author) stands above its title in every language.
          eyebrow: raw.fm["eyebrow"] ?? (post ? postEyebrow(post) : undefined),
          date: post?.date,
          author: post?.author,
        },
      });
    }
  }

  const catalog = industries(apps);
  const industryPage = {
    layout: "industry",
    section: "industries",
    body: "",
    editPath: "src/web/apps/site/data/industry-stories.json",
  };
  add("en", "/industries/", {
    ...industryPage,
    title: "Industries",
    description: "Find your industry and explore the apps for a typical working day.",
    mirror: catalog.map((i) => `- [${i.name}](${i.href}) — ${i.title}`).join("\n"),
  });
  for (const entry of catalog) {
    add("en", entry.href, {
      ...industryPage,
      title: entry.name,
      seoTitle: "Business software for " + entry.name,
      description: entry.title + ". " + entry.steps[0]!.text,
      extra: { industry: entry.slug },
      mirror: [
        entry.title,
        ...entry.steps.map(
          (step) => `## ${step.title}\n\n${step.text}\n\n![${step.name}](${step.path})`,
        ),
        "## Included apps",
        ...entry.modules.map((a) => `- [${a.name}](${a.href}) — ${a.tagline}`),
        SIGN_UP ? `[Start free trial](/app/?industry=${entry.slug})` : "",
      ].join("\n\n"),
    });
  }
  write(join(GEN, "industries.json"), JSON.stringify(catalog));

  // 4. Alternates: translated (non-fallback) variants only, plus x-default for English.
  const byPath = new Map<string, PageRecord[]>();
  for (const r of records) byPath.set(r.path, [...(byPath.get(r.path) ?? []), r]);
  for (const r of records) {
    const group = (byPath.get(r.path) ?? []).filter((x) => !x.fallback);
    r.alternates = r.fallback
      ? []
      : group.map((x) => ({ lang: messages[x.locale].htmlLang, url: x.url }));
  }

  // 5. Docs navigation per locale.
  const docsNav: Record<string, unknown> = {};
  for (const l of LOCALES) {
    docsNav[l] = DOCS_NAV.map((g) => ({
      group: g.group,
      title: messages[l].docs.groups[g.group],
      pages: g.pages.map((p) => {
        const r = records.find((x) => x.locale === l && x.path === p)!;
        return { path: p, url: r.fallback ? p : r.url, title: r.title, fallback: r.fallback };
      }),
    }));
  }

  // 6. Write the VitePress source tree and the Markdown mirrors.
  for (const { rec, fm, body, mirror } of out) {
    const file = rec.path === "/" ? "index.md" : `${rec.path.slice(1)}index.md`;
    const dest = join(SRC, rec.locale === DEFAULT_LOCALE ? "" : rec.locale, file);
    const frontmatter = { ...fm, alternates: rec.alternates, mdUrl: rec.mdUrl };
    write(dest, `${yaml(frontmatter)}${body}\n`);
    const canonicalUrl = `${SITE_URL}${rec.fallback ? rec.path : rec.url}`;
    const mirrorFile = join(GEN, "mirror", rec.mdUrl);
    write(
      mirrorFile,
      `---\ntitle: ${JSON.stringify(rec.title)}\ndescription: ${JSON.stringify(rec.description)}\ncanonical: ${JSON.stringify(canonicalUrl)}\nlang: ${JSON.stringify(messages[rec.locale].htmlLang)}\n---\n\n# ${rec.title}\n\n${mirror.trim()}\n`,
    );
  }

  // The 404 page: VitePress renders its own 404.html as an empty shell, so the real one is a normal
  // page that postbuild copies to 404.html.
  write(
    join(SRC, "page-not-found/index.md"),
    `---\ntitle: "Page not found"\ndescription: "This page does not exist."\nlayout: "notfound"\nlocale: "en"\nnoindex: true\n---\n`,
  );

  // 7. Static assets: logos, ASCII field, client scripts.
  const brandDir = join(SRC, "public/brand");
  const svgDoc = (inner: string, color: string) =>
    inner.replace("<svg ", `<svg xmlns="http://www.w3.org/2000/svg" style="color:${color}" `);
  write(join(brandDir, "obop-logo.svg"), svgDoc(logoSvg("full", 48, "obop"), "#1c1b22"));
  write(join(brandDir, "obop-logo-white.svg"), svgDoc(logoSvg("full", 48, "obop"), "#f2f1f7"));
  write(join(brandDir, "obop-logo-black.svg"), svgDoc(logoSvg("full", 48, "obop"), "#000000"));
  write(join(brandDir, "obop-mark.svg"), svgDoc(logoSvg("mark", 48, "obop"), "#1c1b22"));
  write(join(brandDir, "obop-wordmark.svg"), svgDoc(logoSvg("word", 48, "obop"), "#1c1b22"));
  cpSync(join(SITE_ROOT, "public"), join(SRC, "public"), { recursive: true });
  mkdirSync(join(SRC, "public/site"), { recursive: true });
  if (collector)
    cpSync(
      join(WORKSPACE, "crates/kernel/obop-http/src/observe.js"),
      join(SRC, "public/site/observe.js"),
    );
  cpSync(join(SITE_ROOT, "client"), join(SRC, "public/site"), { recursive: true });

  // 8. Data for the theme and the post-build step.
  write(
    join(GEN, "apps.json"),
    JSON.stringify(
      apps.map((a) => ({
        id: a.id,
        slug: a.slug,
        name: a.name,
        // The name each translated page uses, where it differs from the English one.
        names: Object.fromEntries(
          LOCALES.flatMap((l) => {
            const n = appName(a, l);
            return n === a.name ? [] : [[l, n]];
          }),
        ),
        category: a.category,
        builtin: a.builtin,
        tagline: a.tagline,
      })),
    ),
  );
  write(join(GEN, "core.json"), JSON.stringify({ version: CORE_VERSION }));
  write(join(GEN, "docs-nav.json"), JSON.stringify(docsNav));
  write(
    join(GEN, "translated.json"),
    JSON.stringify(Object.fromEntries([...translated].map(([l, s]) => [l, [...s]]))),
  );
  write(join(GEN, "pages.json"), JSON.stringify(records));
  const titles: Record<string, Record<string, string>> = {};
  for (const r of records) (titles[r.locale] ??= {})[r.path] = r.title;
  write(join(GEN, "titles.json"), JSON.stringify(titles));
  write(join(GEN, "apps-full.json"), JSON.stringify(apps));

  // 9. Translation status must cover every translated page.
  for (const l of LOCALES) {
    if (l === DEFAULT_LOCALE) continue;
    const file = join(SITE_ROOT, "content", l, "translation-status.json");
    if (!existsSync(file)) throw new Error(`missing ${relative(REPO_ROOT, file)}`);
    const status = JSON.parse(readFileSync(file, "utf8")) as Record<string, string>;
    const expected = [
      "ui",
      "home",
      "apps",
      "pricing",
      ...[...authored.get(l)!.keys()].map((p) => p),
    ];
    for (const k of expected)
      if (!(k in status)) throw new Error(`${l}: translation-status.json lacks ${k}`);
    for (const [k, v] of Object.entries(status)) {
      if (!["machine-drafted", "reviewed"].includes(v))
        throw new Error(`${l}: bad status for ${k}`);
      if (!expected.includes(k))
        throw new Error(`${l}: translation-status.json lists unknown page ${k}`);
    }
  }
  return records;
}

if (isMain(import.meta.url)) {
  const records = assemble();
  console.log(`assembled ${records.length} pages for ${LOCALES.length} locales`);
}
