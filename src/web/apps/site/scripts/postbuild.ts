// Everything that needs the finished pages: Markdown mirrors, search indexes, social cards,
// sitemaps, robots.txt, llms.txt, security.txt. Runs after `vitepress build`.
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { DOCS_NAV } from "../data/docs-nav.ts";
import { LOCALES, messages } from "../i18n/index.ts";
import type { PageRecord } from "./assemble.ts";
import { FEED_PATH, isPost, rssFeed, type Post } from "./lib/blog.ts";
import { loadChangelog } from "./lib/changelog.ts";
import { appleTouchIcon, cardSvg, renderPng } from "./lib/og.ts";
import { OPENAPI_PATH, publishOpenApi } from "./lib/openapi.ts";
import {
  DIST,
  GEN,
  GITHUB,
  REPO_ROOT,
  SIGN_UP,
  SITE_ROOT,
  SITE_URL,
  SRC,
  leadsToSignUp,
} from "./lib/paths.ts";

function write(rel: string, content: string | Buffer) {
  const file = join(DIST, rel);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, content);
}
const xml = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** Social card path for a page, shared with the <meta> tags written in .vitepress/config.ts. */
export const ogPath = (locale: string, path: string) =>
  `/og/${locale}${path === "/" ? "/home" : path.slice(0, -1)}.png`;

/** AI crawlers and agents, allowed by name so the intent is explicit. */
const AI_AGENTS = [
  "GPTBot",
  "ChatGPT-User",
  "OAI-SearchBot",
  "ClaudeBot",
  "Claude-User",
  "Claude-SearchBot",
  "anthropic-ai",
  "Claude-Web",
  "PerplexityBot",
  "Perplexity-User",
  "Google-Extended",
  "GoogleOther",
  "Applebot-Extended",
  "Bingbot",
  "Amazonbot",
  "Meta-ExternalAgent",
  "Meta-ExternalFetcher",
  "CCBot",
  "cohere-ai",
  "DuckAssistBot",
  "MistralAI-User",
  "YouBot",
];

/**
 * The date each page last changed, for the sitemap's <lastmod>. It must not move on a redeploy:
 * Google reads a new <lastmod> as "this page changed". The Docker build has no .git, so neither
 * the build time nor the newest commit can be the source. Each page is matched by a hash of its
 * title, description and text against data/lastmod.json, which a build in a git checkout keeps up
 * to date (commit it with the change): an unchanged page keeps its date, a changed one gets the
 * day of that build. A page the file does not know gets no <lastmod> rather than a wrong one.
 */
function pageDates(pages: PageRecord[], seed: string | undefined): Map<string, string> {
  const file = join(SITE_ROOT, "data", "lastmod.json");
  const known: Record<string, { hash: string; date: string }> = existsSync(file)
    ? JSON.parse(readFileSync(file, "utf8"))
    : {};
  const inGit = existsSync(join(REPO_ROOT, ".git"));
  const today = new Date().toISOString().slice(0, 10);
  const next: Record<string, { hash: string; date: string }> = {};
  const out = new Map<string, string>();
  for (const r of pages) {
    const hash = createHash("sha256")
      .update(`${r.title}\n${r.description}\n${r.text}`)
      .digest("hex")
      .slice(0, 16);
    const k = known[r.url];
    const date = k?.hash === hash ? k.date : inGit ? (k ? today : (seed ?? today)) : undefined;
    if (date) {
      out.set(r.url, date);
      next[r.url] = { hash, date };
    }
  }
  if (inGit) {
    const text = `${JSON.stringify(Object.fromEntries(Object.entries(next).sort(([a], [b]) => a.localeCompare(b))), null, 2)}\n`;
    if (!existsSync(file) || readFileSync(file, "utf8") !== text) writeFileSync(file, text);
  }
  return out;
}

export async function postbuild(records: PageRecord[]): Promise<void> {
  const real = records.filter((r) => !r.fallback);
  const { entries } = loadChangelog();
  const dateOf = pageDates(real, entries[0]?.date);
  const lastmod = [...dateOf.values()].sort().at(-1) ?? entries[0]?.date ?? "";

  // 1. No framework JavaScript is shipped (see transformHtml in .vitepress/config.ts).
  rmSync(join(DIST, "hashmap.json"), { force: true });
  const assets = join(DIST, "assets");
  for (const f of readdirSync(assets)) if (f.endsWith(".js")) rmSync(join(assets, f));
  // The runtime chunks VitePress puts beside them (framework, theme, metadata) are requested by no
  // page either: they would only be dead weight on the server.
  const chunks = join(assets, "chunks");
  if (existsSync(chunks)) {
    for (const f of readdirSync(chunks)) if (f.endsWith(".js")) rmSync(join(chunks, f));
    if (readdirSync(chunks).length === 0) rmSync(chunks, { recursive: true });
  }
  for (const r of records) {
    const file = join(DIST, r.url === "/" ? "index.html" : `${r.url.slice(1)}index.html`);
    let html = readFileSync(file, "utf8");
    html = html
      .replace(/<script id="check-mac-os">[\s\S]*?<\/script>\s*/g, "")
      .replace(/\n\s*\n(\s*\n)+/g, "\n");
    writeFileSync(file, html);
  }

  // Static files (logos, client scripts): copied here so nothing depends on how the bundler treats public/.
  cpSync(join(SRC, "public"), DIST, { recursive: true });

  // The friendly 404 page, rendered as a normal page, becomes 404.html (the server answers with it).
  cpSync(join(DIST, "page-not-found/index.html"), join(DIST, "404.html"));
  rmSync(join(DIST, "page-not-found"), { recursive: true, force: true });

  // 2. Markdown mirrors (made by assemble.ts) next to every page.
  cpSync(join(GEN, "mirror"), DIST, { recursive: true });

  // 2a. Without a sign-up app (OBOP_SITE_SIGNUP=0) no page may lead to it: a visitor would meet a 404.
  if (!SIGN_UP) {
    const lost = readdirSync(DIST, { recursive: true, encoding: "utf8" }).filter(
      (f) => /\.(html|md)$/.test(f) && leadsToSignUp(readFileSync(join(DIST, f), "utf8")),
    );
    if (lost.length)
      throw new Error(`OBOP_SITE_SIGNUP=0, but these pages link to /app/: ${lost.join(", ")}`);
  }

  // 2b. The canonical page of every Markdown mirror, for the server's Link header
  // (deploy/site.nginx.conf): a mirror is a copy of its page and must not be indexed beside it. It is
  // not a public file, so it is written beside dist, not into it.
  writeFileSync(
    join(GEN, "md-canonical.map"),
    records
      .map(
        (r) => `"${r.mdUrl}" "<${SITE_URL}${r.fallback ? r.path : r.url}>; rel=\\"canonical\\"";`,
      )
      .join("\n") + "\n",
  );

  // 3. Search indexes, one per language: [url, title, text, headings].
  for (const l of LOCALES) {
    const idx = records
      .filter((r) => r.locale === l && r.section !== "search")
      // An app page keeps two stretches (see assemble.ts), so it may be twice as long.
      .map((r) => [
        r.fallback ? r.path : r.url,
        r.title,
        r.text.slice(0, r.path.startsWith("/apps/") ? 5100 : 2500),
        r.headings.join(" "),
      ]);
    write(`search/${l}.json`, JSON.stringify(idx));
  }

  // 4. Social cards for every translated page, and the touch icon.
  const seen = new Map<string, Buffer>();
  const labelFor = (locale: (typeof LOCALES)[number], section: string) =>
    messages[locale].nav.find((n) => n.href === `/${section}/`)?.label ?? "obop";
  for (const r of real) {
    const card = {
      title: r.title,
      description: r.description,
      label: labelFor(r.locale, r.section),
    };
    const key = createHash("sha1").update(JSON.stringify(card)).digest("hex");
    let png = seen.get(key);
    if (!png) {
      png = renderPng(cardSvg(card));
      seen.set(key, png);
    }
    write(ogPath(r.locale, r.path), png);
  }
  write(
    "og/default.png",
    renderPng(
      cardSvg({
        title: "One business. One platform.",
        description: messages.en.description,
        label: "obop",
      }),
    ),
  );
  write("apple-touch-icon.png", appleTouchIcon());

  // 5. Sitemaps: one per language with hreflang alternates, and an index that includes the forum's.
  const loc = (u: string) => `${SITE_URL}${u}`;
  for (const l of LOCALES) {
    const urls = real
      .filter((r) => r.locale === l && r.section !== "search")
      .map((r) => {
        const alts = r.alternates.map(
          (a) => `    <xhtml:link rel="alternate" hreflang="${a.lang}" href="${xml(loc(a.url))}"/>`,
        );
        if (r.alternates.length)
          alts.push(
            `    <xhtml:link rel="alternate" hreflang="x-default" href="${xml(loc(r.path))}"/>`,
          );
        const date = dateOf.get(r.url);
        const mod = date ? `    <lastmod>${date}</lastmod>\n` : "";
        return `  <url>\n    <loc>${xml(loc(r.url))}</loc>\n${mod}${alts.join("\n")}\n  </url>`;
      });
    write(
      `sitemap-${l}.xml`,
      `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n${urls.join("\n")}\n</urlset>\n`,
    );
  }
  // The forum is part of a control plane, not of the static files. A site served on its own
  // (deploy/site.Dockerfile sets OBOP_SITE_FORUM=0) must not point crawlers at a sitemap it lacks.
  const forum = process.env.OBOP_SITE_FORUM !== "0";
  const index = [
    ...LOCALES.map((l) => `sitemap-${l}.xml`),
    ...(forum ? ["community/sitemap.xml"] : []),
  ];
  write(
    "sitemap.xml",
    `<?xml version="1.0" encoding="UTF-8"?>\n<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${index
      .map(
        (f) =>
          `  <sitemap>\n    <loc>${loc(`/${f}`)}</loc>\n    <lastmod>${lastmod}</lastmod>\n  </sitemap>`,
      )
      .join("\n")}\n</sitemapindex>\n`,
  );

  // 6. robots.txt: everything is allowed, AI crawlers by name.
  write(
    "robots.txt",
    [
      "# obop: everything public is open to people, search engines and AI agents.",
      "User-agent: *",
      "Allow: /",
      "",
      ...AI_AGENTS.flatMap((a) => [`User-agent: ${a}`, "Allow: /", ""]),
      `Sitemap: ${loc("/sitemap.xml")}`,
      ...(forum ? [`Sitemap: ${loc("/community/sitemap.xml")}`] : []),
      "",
    ].join("\n"),
  );

  // 6b. The OpenAPI document of an instance, a checked copy of the committed one (lib/openapi.ts).
  publishOpenApi(DIST);

  // 7. llms.txt and llms-full.txt (llmstxt.org).
  const en = real.filter((r) => r.locale === "en");
  const by = (p: string) => en.find((r) => r.path === p);
  const link = (r: PageRecord) => `- [${r.title}](${loc(r.mdUrl)}): ${r.description}`;
  const section = (title: string, paths: string[]) => [
    `## ${title}`,
    "",
    ...paths
      .map(by)
      .filter((r): r is PageRecord => !!r)
      .map(link),
    "",
  ];
  const groupTitle: Record<string, string> = {
    start: "Documentation",
    concepts: "Concepts",
    agents: "Agents: set up AI agents to work with obop",
    reference: "Reference",
  };
  // The English posts, newest first: the Blog section of llms.txt and the RSS feed (7b).
  const posts: Post[] = en
    .filter((r) => isPost(r.path) && r.date)
    .map((r) => ({
      path: r.path,
      title: r.title,
      description: r.description,
      date: r.date!,
      author: r.author,
    }))
    .sort((a, b) => b.date.localeCompare(a.date) || a.title.localeCompare(b.title));
  const llms = [
    "# obop",
    "",
    `> ${messages.en.description} Open source, written in Rust, runs on SQLite or PostgreSQL. Status: below version 1.0; the built-in apps are marked Stable, the other apps Beta or Experimental; see the roadmap for what is built.`,
    "",
    "Each link below is the Markdown version of a page. Every page of the site also exists as Markdown at its address with .md instead of the trailing slash. SpaceCorps does not offer hosted obop instances yet: you run obop yourself, with Docker and PostgreSQL or locally on SQLite. Prices on the site are planned and not charged yet.",
    "",
    "## When to use obop",
    "",
    "Reach for obop when the job is running a small or mid-sized business on one shared database: contacts, leads and quotes, sales orders, invoices, stock, purchasing, HR, projects, support tickets, a web shop. It fits when you want an AI agent to read and draft business records safely: an agent works under a scoped token, sees personal fields masked and never sees fields of the financial, confidential HR, special-category or secret data classes, and can only propose the steps that need approval (every delete, and the actions a module marks, such as posting an invoice or paying an expense) for a person to approve.",
    "",
    "How an agent should call obop:",
    "",
    "- Use the instance REST API (`POST /api/<model>/<command>`, with `list`, `search`, `get`, `create`, `update`, `delete` and per-model actions), described by the OpenAPI document at `/api/openapi.json` on the instance, or connect over MCP with `obop mcp --token <agent token>` (stdio) or to the `/mcp` endpoint of the instance (HTTP).",
    `- Read the API before you have an instance: [OpenAPI document of an obop instance](${loc(OPENAPI_PATH)}) (OpenAPI 3.1, JSON), the document an instance serves at \`/api/openapi.json\` to an account that holds every permission group, for the modules built into obop. It does not cover marketplace packages; an instance's own document adds the packages it installed and lists only the commands your token may use.`,
    "- Ask `GET /api/meta` first: it lists exactly the models, fields and actions your token may use.",
    "- Treat a 202 `approval_required` response as a proposal: stop and ask the human to approve the plan.",
    "- A control plane (`obop platform serve`) describes its API (sign up, create and delete instances) at `/openapi.json` on its own address.",
    "",
    "Do not use obop for payments processing, payroll filing, or workloads that need code inside modules or a history of changes to business records. Row-level rules (a person sees only some records) exist in some apps only. See the roadmap for what is built.",
    "",
    ...DOCS_NAV.flatMap((g) => section(groupTitle[g.group]!, g.pages)),
    ...section("Product", [
      "/platform/",
      "/assistant/",
      "/marketplace/",
      "/pricing/",
      "/apps/",
      "/roadmap/",
      "/changelog/",
      "/blog/",
    ]),
    "## Blog",
    "",
    ...posts.map((p) => `- [${p.title}](${loc(by(p.path)!.mdUrl)}): ${p.date}. ${p.description}`),
    `- [RSS feed](${loc(FEED_PATH)}): every post, newest first`,
    "",
    "## Apps",
    "",
    ...en.filter((r) => /^\/apps\/[^/]+\/$/.test(r.path)).map(link),
    "",
    ...section("Company and trust", [
      "/about/",
      "/security/",
      "/privacy/",
      "/terms/",
      "/contact/",
      "/brand/",
      "/about/community/",
      "/about/status/",
    ]),
    "## Optional",
    "",
    ...LOCALES.filter((l) => l !== "en").map(
      (l) =>
        `- [${messages[l].langName}](${loc(`/${l}/index.md`)}): the site in ${messages[l].langName}`,
    ),
    `- [Source code](${GITHUB}): the repository`,
    `- [Full documentation in one file](${loc("/llms-full.txt")}): the text of every English page`,
    `- [Agent skill](${loc("/.well-known/agent-skills/obop/SKILL.md")}): how an agent connects to an obop instance and what the server enforces`,
    "",
  ];
  write("llms.txt", llms.join("\n"));

  // 7b. The blog's RSS feed (English posts).
  write(
    FEED_PATH.slice(1),
    rssFeed(posts, {
      url: SITE_URL,
      title: "obop blog",
      description: by("/blog/")?.description ?? messages.en.description,
    }),
  );
  const full = en
    .filter((r) => r.section !== "search")
    .map((r) => {
      const md = readFileSync(join(GEN, "mirror", r.mdUrl), "utf8").replace(
        /^---[\s\S]*?---\n+/,
        "",
      );
      return `${md.trim()}\n\nSource: ${loc(r.url)}`;
    });
  write(
    "llms-full.txt",
    `# obop: full text\n\n> ${messages.en.description}\n\n${full.join("\n\n---\n\n")}\n`,
  );

  // 8. Trust files.
  const expires = new Date(Date.now() + 365 * 24 * 3600 * 1000)
    .toISOString()
    .replace(/\.\d+Z$/, "Z");
  write(
    ".well-known/security.txt",
    [
      `Contact: ${GITHUB}/security/advisories/new`,
      `Expires: ${expires}`,
      "Preferred-Languages: en, de, fr, pl, fi, sv, es",
      `Canonical: ${loc("/.well-known/security.txt")}`,
      `Policy: ${loc("/security/")}`,
      "",
    ].join("\n"),
  );
  write(
    "humans.txt",
    "/* obop */\nProject: obop, an open-source business platform\nSource: " +
      GITHUB +
      "\nStandards: HTML5, CSS3, WCAG 2.2 AA target\nSoftware: VitePress, Vite+, Rust\n",
  );

  // 9. Files for agents. The Markdown 404 is the body the server sends with status 404 when a
  // request asks for text/markdown (deploy/site.nginx.conf; website.rs writes the same text inline).
  write(
    "404.md",
    [
      "# Page not found",
      "",
      "No page exists at this address. This is a real 404.",
      "",
      "Where to go next:",
      "",
      `- [Documentation](${loc("/docs.md")}): getting started, concepts, the agent setup guides and the API reference`,
      `- [llms.txt](${loc("/llms.txt")}): the site map for AI agents, with a link to the Markdown version of every page`,
      `- [Sitemap](${loc("/sitemap.xml")}): every page`,
      `- [Home](${loc("/index.md")})`,
      "",
    ].join("\n"),
  );
  // The Agent Skills index (discovery v0.2.0) lists each SKILL.md under public/ with its digest, so
  // it changes whenever a skill does. The ARD catalog names the same resources for agent registries.
  const skillsDir = join(SRC, "public/.well-known/agent-skills");
  const skills = readdirSync(skillsDir, { withFileTypes: true })
    .filter((d) => d.isDirectory() && existsSync(join(skillsDir, d.name, "SKILL.md")))
    .map((d) => {
      const body = readFileSync(join(skillsDir, d.name, "SKILL.md"));
      const description = /^description:\s*(.+)$/m.exec(body.toString("utf8"))?.[1]?.trim() ?? "";
      return {
        name: d.name,
        type: "skill-md",
        description,
        url: loc(`/.well-known/agent-skills/${d.name}/SKILL.md`),
        digest: `sha256:${createHash("sha256").update(body).digest("hex")}`,
      };
    });
  write(
    ".well-known/agent-skills/index.json",
    `${JSON.stringify({ $schema: "https://schemas.agentskills.io/discovery/0.2.0/schema.json", skills }, null, 2)}\n`,
  );
  const host = new URL(SITE_URL).host;
  write(
    ".well-known/ard.json",
    `${JSON.stringify(
      {
        entries: [
          ...skills.map((s) => ({
            identifier: `urn:air:${host}:skill:${s.name}`,
            displayName: "obop agent skill",
            type: "application/agent-skills+md",
            url: s.url,
            capabilities: ["MCP connection", "REST API", "obop CLI", "approval plans", "masking"],
            description: s.description,
            representativeQueries: [
              "connect Claude to an obop instance over MCP",
              "create a scoped agent token for obop",
              "draft a sales quote in obop",
              "open-source ERP an AI agent can use safely",
            ],
          })),
          {
            identifier: `urn:air:${host}:docs:llms`,
            displayName: "obop documentation for agents",
            type: "text/markdown",
            url: loc("/llms.txt"),
            capabilities: ["documentation", "markdown mirrors", "full text"],
            description:
              "The llms.txt index of the obop website: every page as Markdown, the agent guides, the API reference and the roadmap.",
            representativeQueries: [
              "what is obop",
              "how do obop approvals work",
              "self-host obop with Docker and PostgreSQL",
            ],
          },
        ],
      },
      null,
      2,
    )}\n`,
  );

  // 10. Sanity checks that a deploy depends on.
  for (const f of [
    "404.html",
    "404.md",
    ".well-known/ard.json",
    ".well-known/agent-skills/index.json",
    "index.html",
    "sitemap.xml",
    "robots.txt",
    "llms.txt",
    OPENAPI_PATH.slice(1),
    "de/index.html",
  ]) {
    if (!existsSync(join(DIST, f))) throw new Error(`build output lacks ${f}`);
  }
}
