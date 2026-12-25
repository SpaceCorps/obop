import { existsSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vite-plus/test";
import { DOCS_NAV } from "../../data/docs-nav.ts";
import { LOCALES, messages } from "../../i18n/index.ts";
import { homeMirror } from "./mirror.ts";
import { SITE_ROOT, WORKSPACE } from "./paths.ts";
import { slugify } from "./slug.ts";

// The public page about the AI assistant, its manual, and the settings reference (docs/ISSUES.md
// Z43). What they say is held to the code of the agent and to the words of the back office here;
// the browser tests look at the built pages.
type Locale = (typeof LOCALES)[number];
const page = (locale: Locale, path: string) =>
  readFileSync(join(SITE_ROOT, "content", locale, `${path}.md`), "utf8");
const agent = (file: string) =>
  readFileSync(join(WORKSPACE, "crates/kernel/obop-agent/src", file), "utf8");
const platform = (file: string) =>
  readFileSync(join(WORKSPACE, "crates/kernel/obop-platform/src", file), "utf8");
const PAGES = ["assistant", "docs/assistant"] as const;

/** A string of the back office as a person reads it in this language. */
const shown = (locale: Locale, source: string): string => {
  if (locale === "en") return source;
  const file = join(WORKSPACE, "web/apps/backoffice/locales", locale, "messages.json");
  const text = (JSON.parse(readFileSync(file, "utf8")) as Record<string, string>)[source];
  expect(text, `${locale}: "${source}" in the back office`).toBeTruthy();
  // The site writes straight apostrophes, the back office curved ones.
  return text!.replaceAll("’", "'").replace(/\.$/, "");
};
/** The rows of a Markdown table as cells, without the head and the rule. */
const rows = (md: string, first: RegExp) =>
  md
    .split("\n")
    .filter((l) => l.startsWith("|"))
    .map((l) =>
      l
        .split("|")
        .slice(1, -1)
        .map((c) => c.trim()),
    )
    .filter((c) => first.test(c[0]!));
/** The number a constant or a field of the Rust source has. */
const rust = (file: string, name: string): number => {
  const m = new RegExp(`${name}(?:: \\w+ =|:) ([\\d_]+)`).exec(agent(file));
  expect(m, `${name} in ${file}`).not.toBeNull();
  return Number(m![1]!.replaceAll("_", ""));
};
/** Every number of a text, whatever separates its thousands: 80,000, 80.000 or 80 000. */
const numbers = (text: string) =>
  [...text.matchAll(/\d+(?:[., \u00a0\u202f]\d{3})*/g)].map((m) =>
    Number(m[0].replace(/[., \u00a0\u202f]/g, "")),
  );

const LEVELS = [
  ...agent("settings.rs")
    .slice(0, agent("settings.rs").indexOf("DEFAULT_LEVEL"))
    .matchAll(/\(\s*"([^"]+)",\s*"[^"]+",?\s*\)/g),
].map((m) => m[1]!);

test("the agent has the four levels the pages describe", () => {
  expect(LEVELS).toEqual(["Read only", "Read and draft", "Assistant", "Full"]);
});

describe("the assistant has a page, a manual and a place in the menu in every language", () => {
  for (const locale of LOCALES) {
    test(locale, () => {
      const m = messages[locale];
      expect(m.nav.map((n) => n.href)).toContain("/assistant/");
      expect(JSON.stringify(m.footer)).toContain('"/assistant/"');
      // The start page says it too, and so does its Markdown copy.
      const home = homeMirror(m, "", [], true);
      expect(home).toContain(m.home.assistantTitle);
      expect(home).toContain("(/assistant/)");
      if (locale === "en") return;
      const status = JSON.parse(
        readFileSync(join(SITE_ROOT, "content", locale, "translation-status.json"), "utf8"),
      ) as Record<string, string>;
      for (const p of PAGES) expect(status[`/${p}/`], `${locale} /${p}/`).toBeTruthy();
    });
  }

  test("the manual is in the navigation of the documentation", () => {
    expect(DOCS_NAV.flatMap((g) => g.pages)).toContain("/docs/assistant/");
  });
});

describe("the pages use the words of the back office", () => {
  for (const locale of LOCALES) {
    test(locale, () => {
      const about = page(locale, "assistant");
      const manual = page(locale, "docs/assistant");
      const names = LEVELS.map((l) => shown(locale, l));
      // The table of the levels: one row for each, in their order.
      const table = rows(about, new RegExp(`^(?:${names.join("|")})$`));
      expect(
        table.map((r) => r[0]),
        `${locale}: the rows`,
      ).toEqual(names);
      const setting = rows(manual, /^`OBOP_AI_AUTONOMY`$/)[0]!;
      names.forEach((n, i) => expect(setting[1], locale).toContain(`\`${i}\` ${n}`));
      expect(setting[2], `${locale}: the level of a new instance`).toBe(
        `\`${rust("settings.rs", "DEFAULT_LEVEL")}\``,
      );
      for (const word of ["AI assistant", "Reject", "Approve and create"])
        expect(about, locale).toContain(shown(locale, word));
      for (const word of [
        "AI assistant",
        "Open as a full page",
        "Waiting for your approval",
        "Review",
        "Approve and create",
        "Approve and save",
        "Approve and delete",
        "Reject",
        "Approvals",
        "Chat history",
        "Delete",
        "Save",
        "Turn the AI assistant on",
        "AI is not set up",
        "Stop",
      ])
        expect(manual, `${locale}: ${word}`).toContain(shown(locale, word));
    });
  }
});

// Some answers the server words itself, in the language of the request (`words.rs` and
// `egress.rs`, in the order of the languages here); the panel shows them as they come. The manual
// lists them, so its rows are those words.
describe("the manual has the server's own messages in the server's words", () => {
  /** The seven sentences of a constant, written the way the site writes them: straight apostrophes. */
  const sentences = (file: string, constant: RegExp) =>
    [...(constant.exec(agent(file))?.[1] ?? "").matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) =>
      m[1]!.replaceAll("’", "'"),
    );
  const busy = sentences("words.rs", /const BUSY_INSTANCE: Words = Words\(\[([\s\S]*?)\n\]\);/);
  const flowsOff = sentences("egress.rs", /const FLOWS_OFF: Words = \[([\s\S]*?)\n\];/);
  const host = sentences("egress.rs", /const HOST_NOT_ALLOWED: Words = \[([\s\S]*?)\n\];/);
  test("one sentence for each language", () => {
    for (const said of [busy, flowsOff, host]) expect(said).toHaveLength(LOCALES.length);
  });
  LOCALES.forEach((locale, n) => {
    test(locale, () => {
      const listed = rows(page(locale, "docs/assistant"), /./).map((r) => r[0]);
      // The row of a full instance has its first sentence only.
      expect(listed).toContain(/^.*?\./.exec(busy[n]!)![0]);
      expect(listed).toContain(flowsOff[n]);
      expect(listed).toContain(host[n]);
    });
  });
});

describe("the numbers and settings are those of the agent", () => {
  const read = [
    ...new Set([...agent("settings.rs").matchAll(/env\("(\w+)"\)/g)].map((m) => m[1]!)),
  ];

  test("the agent reads the settings the pages name", () => {
    expect(read.length).toBeGreaterThan(5);
    const reference = page("en", "docs/reference/environment");
    for (const name of read) expect(reference, name).toContain(`| \`${name}\``);
  });

  for (const locale of LOCALES) {
    test(locale, () => {
      const manual = page(locale, "docs/assistant");
      // The plan's name is the control plane's to set and does nothing on an own server.
      for (const name of read.filter((n) => n !== "OBOP_AI_PLAN"))
        expect(rows(manual, new RegExp(`^\`${name}\`$`)), `${locale}: ${name}`).toHaveLength(1);
      const model = /DEFAULT_MODEL: &str = "([^"]+)"/.exec(agent("settings.rs"))![1]!;
      expect(rows(manual, /^`OBOP_AI_MODEL`$/)[0]![2], locale).toContain(`\`${model}\``);
      expect(numbers(rows(manual, /^`OBOP_AI_MODELS`$/)[0]![1]!), locale).toEqual([
        rust("settings.rs", "MAX_MODELS"),
      ]);
      // The section of the limits is the last but one; its first three points are caps in the code.
      const limits = manual
        .split(/^## /m)
        .at(-2)!
        .split("\n")
        .filter((l) => l.startsWith("- "));
      expect(limits, locale).toHaveLength(4);
      expect(numbers(limits[0]!), locale).toEqual([
        rust("turn.rs", "max_seconds"),
        rust("turn.rs", "max_steps"),
        rust("turn.rs", "max_tokens"),
        rust("turn.rs", "MAX_WRITES_PER_TURN"),
      ]);
      expect(numbers(limits[1]!), locale).toEqual([
        rust("chat.rs", "SENDS_PER_MINUTE"),
        rust("chat.rs", "MAX_RUNNING_TURNS"),
      ]);
      // How many earlier messages go to the model with a question, on both pages; the manual has
      // the bound on their characters too.
      const kept = rust("chat.rs", "REPLAY_MESSAGES");
      expect(numbers(limits[2]!), locale).toEqual([kept, rust("chat.rs", "REPLAY_CHARS")]);
      const sent = page(locale, "assistant")
        .split(/^## /m)
        .at(-2)!
        .split("\n")
        .find((l) => l.startsWith("- "))!;
      expect(numbers(sent), `${locale}: what is sent with a question`).toEqual([kept]);
    });
  }

  test("the reference names every setting of the plans, the proxy, the trial and the sign-up", () => {
    const names = new Set(
      ["settings.rs", "trial.rs", "google.rs"].flatMap((f) =>
        [
          ...platform(f).matchAll(
            /"(OBOP_(?:ALLOW_FREE_HOSTED|(?:GOOGLE|LLMPROXY|PLATFORM|STRIPE|TRIAL)_\w*[A-Z]))"/g,
          ),
        ].map((m) => m[1]!),
      ),
    );
    // For the tests of the Google sign-in only, and refused on a public address.
    names.delete("OBOP_GOOGLE_TEST_BASE");
    expect(names.size).toBeGreaterThan(12);
    const reference = page("en", "docs/reference/environment");
    for (const name of names) expect(reference, name).toContain(`\`${name}\``);
    expect(reference).toContain("not decided, not offered and not charged");
  });
});

describe("the pictures", () => {
  /** Width and height from the head of a PNG file. */
  const size = (file: string) => {
    const b = readFileSync(file);
    expect(b.subarray(1, 4).toString("latin1"), file).toBe("PNG");
    return [b.readUInt32BE(16), b.readUInt32BE(20)];
  };
  const HOME =
    /src="`?\/pictures\/assistant\/chat\.\$\{locale\}\.png`?"[\s\S]*?width="(\d+)"[\s\S]*?height="(\d+)"/;

  for (const locale of LOCALES) {
    test(locale, () => {
      const about = page(locale, "assistant");
      const shots = [...about.matchAll(/<img ([^>]*)>/g)].map((m) => {
        const attr = (n: string) => new RegExp(`${n}="([^"]*)"`).exec(m[1]!)?.[1] ?? "";
        return { src: attr("src"), alt: attr("alt"), w: +attr("width"), h: +attr("height") };
      });
      expect(shots.map((s) => s.src)).toEqual(
        ["chat", "levels", "approval"].map((n) => `/pictures/assistant/${n}.${locale}.png`),
      );
      for (const s of shots) {
        const file = join(SITE_ROOT, "public", s.src);
        // Sharp on a screen with two device pixels to a CSS pixel, and no layout shift.
        expect(size(file), s.src).toEqual([s.w * 2, s.h * 2]);
        // A page has three of them, so none may be heavy.
        expect(statSync(file).size, s.src).toBeLessThan(90_000);
        expect(s.alt.length, `${s.src}: the text for those who do not see it`).toBeGreaterThan(80);
      }
      // The start page shows the first one, in the language of the page.
      const vue = readFileSync(join(SITE_ROOT, ".vitepress/theme/components/HomePage.vue"), "utf8");
      const home = HOME.exec(vue);
      expect(home, "the picture of the start page").not.toBeNull();
      expect([+home![1]!, +home![2]!]).toEqual([shots[0]!.w, shots[0]!.h]);
      expect(messages[locale].home.assistantAlt.length).toBeGreaterThan(80);
    });
  }
});

describe("a link to a heading of the same page finds it", () => {
  for (const locale of LOCALES) {
    test(locale, () => {
      for (const p of PAGES) {
        const md = page(locale, p);
        const ids = [...md.matchAll(/^#{2,4} (.+)$/gm)].map((m) => slugify(m[1]!));
        const targets = [...md.matchAll(/\]\(#([^)]+)\)/g)].map((m) => m[1]!);
        expect(targets.length, `${locale} /${p}/`).toBeGreaterThan(0);
        for (const t of targets) expect(ids, `${locale} /${p}/ #${t}`).toContain(t);
      }
    });
  }
});

// The hosted service is planned: plans with an AI allowance are a proposal (docs/DECISIONS.md D110,
// OR-40), the free trial has no model (OR-53), and nothing ran against a real one.
describe("the page says what is not there yet", () => {
  const PROPOSAL: Record<Locale, RegExp> = {
    en: /are a proposal\. They are not decided, not offered and not charged/,
    de: /sind ein Vorschlag\. Sie sind nicht beschlossen, werden nicht angeboten und nicht berechnet/,
    fr: /sont une proposition\. Elles ne sont ni décidées, ni proposées à la vente, ni facturées/,
    pl: /to propozycja\. Nie są postanowione, nie są oferowane i nie pobieramy za nie opłat/,
    fi: /ovat ehdotus\. Niistä ei ole päätetty, niitä ei tarjota eikä niistä veloiteta/,
    sv: /är ett förslag\. De är inte beslutade, erbjuds inte och debiteras inte/,
    es: /son una propuesta\. No están decididos, no se ofrecen y no se cobran/,
  };
  // The name of the free trial, whatever ending the sentence gives it.
  const TRIAL: Record<Locale, RegExp> = {
    en: /free trial/,
    de: /kostenlosen Testphase/,
    fr: /essai gratuit/,
    pl: /bezpłatn\S+ wersj\S+ próbn/,
    fi: /lmaisessa kokeilussa/,
    sv: /kostnadsfria provperioden/,
    es: /prueba gratuita/,
  };
  for (const locale of LOCALES) {
    test(locale, () => {
      // It stands first on the page: who reads on knows that the trial has no model and that no
      // real one was tried. The start page says the first of the two as well.
      const first = page(locale, "assistant").split(/^## /m)[1]!;
      const points = first.split("\n").filter((l) => l.startsWith("- "));
      expect(points, locale).toHaveLength(3);
      expect(points[1], locale).toMatch(TRIAL[locale]);
      expect(messages[locale].home.assistantTicks.at(-1), locale).toMatch(TRIAL[locale]);
      expect(points[2], locale).toMatch(PROPOSAL[locale]);
      expect(points[2], locale).toContain("(/pricing/)");
    });
  }
});

test("the picture of the old plan cards is not served any more", () => {
  expect(
    existsSync(
      join(
        SITE_ROOT,
        "public/blog/hosted-obop-with-an-ai-allowance-planned/signup-plan-picker.png",
      ),
    ),
  ).toBe(false);
});
