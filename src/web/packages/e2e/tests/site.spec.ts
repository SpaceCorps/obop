// The public website (web/apps/site, served at the root of the control plane): static HTML that
// must read and navigate without JavaScript, be well-formed for crawlers and agents, and be
// localised. Runs against the built web/site directory.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { messages } from "../../../apps/site/i18n/index.ts";
import { servers } from "../../../apps/site/data/pricing.ts";
import { APP_COPY, BUILTIN_IDS } from "../../../apps/site/data/apps.ts";
import { CLAIMS } from "../../../apps/site/scripts/lib/claims.ts";
import { TECHNICAL, technicalIn } from "../../../apps/site/scripts/lib/plain.ts";
import { platformUrl, workspace, siteDir } from "../support/env.ts";
import { expect, test, unnamedControls } from "../support/fixtures.ts";

const base = () => platformUrl();

/** The product's own name for the Field Service module in German (packages/labels/de/field_service.toml). */
const DE_FIELD_SERVICE = (() => {
  const toml = readFileSync(join(workspace, "packages/labels/de/field_service.toml"), "utf8");
  return /\[labels\.de\.module\]\s*\nname\s*=\s*"([^"]+)"/.exec(toml)![1]!;
})();

/** URLs of every page of one language, from its sitemap. */
async function pagesOf(request: import("@playwright/test").APIRequestContext, locale: string) {
  // A longer wait than the default 10 s: one run in three stalled on the body of a sitemap (headers 200, gzip,
  // chunked) and passed on a rerun; the cause is not known.
  const xml = await (
    await request.get(`${base()}/sitemap-${locale}.xml`, { timeout: 30_000 })
  ).text();
  return [...xml.matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => new URL(m[1]!).pathname);
}

/**
 * The contrast ratio of what is drawn. Colours are read back through a canvas, so tokens written as
 * oklch() or color-mix() count too. The text is mixed with its background (every translucent layer
 * up to the first opaque one) by the opacity of the element and of every ancestor, and a filter (the
 * primary pill's hover is brightness(1.08)) scales the colours it covers, so what is measured is what
 * is drawn and not only what the style sheet says. With a selector: that element. Without one: every
 * text node of <main>, with every fold opened, so a style nobody listed cannot slip through.
 */
async function contrast(page: import("@playwright/test").Page, selector: string | null) {
  return page.evaluate((sel) => {
    const c = document.createElement("canvas");
    c.width = c.height = 1;
    const ctx = c.getContext("2d", { willReadFrequently: true })!;
    const rgba = (color: string) => {
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = "#000";
      ctx.fillStyle = color;
      ctx.fillRect(0, 0, 1, 1);
      return [...ctx.getImageData(0, 0, 1, 1).data];
    };
    const lum = (d: number[]) => {
      const f = (v: number) => {
        const x = Math.min(255, v) / 255;
        return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * f(d[0]!) + 0.7152 * f(d[1]!) + 0.0722 * f(d[2]!);
    };
    const brightness = (n: Element | null) => {
      let f = 1;
      for (; n; n = n.parentElement) {
        const m = /brightness\(([\d.]+)\)/.exec(getComputedStyle(n).filter);
        if (m) f *= Number(m[1]);
      }
      return f;
    };
    const ratio = (el: Element) => {
      // The background: translucent layers over the first opaque one (or the white of the page).
      const layers: number[][] = [];
      let bgNode: Element | null = null;
      for (let n: Element | null = el; n; n = n.parentElement) {
        const d = rgba(getComputedStyle(n).backgroundColor);
        if (d[3]! > 0) layers.push(d);
        if (d[3] === 255) {
          bgNode = n;
          break;
        }
      }
      let bg = [255, 255, 255];
      for (const d of layers.reverse()) {
        const a = d[3]! / 255;
        bg = [0, 1, 2].map((i) => a * d[i]! + (1 - a) * bg[i]!);
      }
      let opacity = 1;
      for (let n: Element | null = el; n; n = n.parentElement)
        opacity *= parseFloat(getComputedStyle(n).opacity);
      const fg = rgba(getComputedStyle(el).color);
      const a = (fg[3]! / 255) * opacity;
      const mixed = [0, 1, 2].map((i) => a * fg[i]! + (1 - a) * bg[i]!);
      const fgScale = brightness(el);
      const bgScale = brightness(bgNode);
      const [l1, l2] = [lum(mixed.map((v) => v * fgScale)), lum(bg.map((v) => v * bgScale))];
      return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
    };
    if (sel) {
      const el = document.querySelector(sel);
      return el ? { texts: 1, worst: [{ at: sel, ratio: ratio(el) }] } : null;
    }
    document
      .querySelectorAll("main details")
      .forEach((d) => ((d as HTMLDetailsElement).open = true));
    const walker = document.createTreeWalker(document.querySelector("main")!, NodeFilter.SHOW_TEXT);
    const seen = new Map<Element, string>();
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const el = n.parentElement;
      // Text with no letter or digit (the zero-width space of a heading's permalink) draws nothing.
      if (!el || !/[\p{L}\p{N}]/u.test(n.textContent ?? "") || el.closest("svg, script, style"))
        continue;
      const r = el.getBoundingClientRect();
      if (r.width < 2 || r.height < 2) continue; // text for screen readers only
      if (!el.checkVisibility({ visibilityProperty: true })) continue;
      if (!seen.has(el)) seen.set(el, (n.textContent ?? "").trim().slice(0, 24));
    }
    const all = [...seen].map(([el, text]) => ({
      at: `${el.tagName.toLowerCase()}${typeof el.className === "string" && el.className ? "." + el.className.split(" ")[0] : ""} "${text}"`,
      ratio: ratio(el),
    }));
    all.sort((a, b) => a.ratio - b.ratio);
    return { texts: all.length, worst: all.slice(0, 5) };
  }, selector);
}

/**
 * Waits for the web fonts the page has asked for, so that a sweep measures the words in the font the
 * visitor gets and not in the fallback of the moment before it loaded (a face for the Polish letters
 * was still loading right after domcontentloaded).
 */
const settle = (page: import("@playwright/test").Page) =>
  page.evaluate(() => document.fonts.ready.then(() => undefined));

/**
 * Opens what an app page keeps closed outside the technical part: the two rows ("Information", "For
 * developers"), the folds of the cards and "Read more". What is inside
 * a closed fold has no box and no inner text, so a walk or a sweep that measures boxes or reads text
 * would see nothing there: the tests that must reach it call this first, and say so. With
 * `technical: false` the "For developers" row stays closed (its tables and permalinks have tests of
 * their own, and are not held to the 44 px of the plain page). Returns how many it opened, so a caller
 * can tell that there was something to open.
 */
const openFolds = (page: import("@playwright/test").Page, technical = true) =>
  page.evaluate((all) => {
    let opened = 0;
    for (const d of document.querySelectorAll<HTMLDetailsElement>("main details")) {
      if (!all && d.closest("#developers")) continue;
      if (!d.open) opened++;
      d.open = true;
    }
    return opened;
  }, technical);

/**
 * The words of the elements that match `selector` which the browser has drawn on two lines, as the
 * visitor's page is drawn: nothing is switched off, so the test sees what the safety nets
 * (overflow-wrap, hyphens) really do. A word is a run of letters and digits up to a hyphen
 * ("AGPL-3.0-only" may break after its hyphen). `wide` counts the words that are wider than the box
 * holding them: nothing can keep those whole, so with `allowWide` they may break (and are only
 * counted, and listed in `wideWords`); every other word that is broken is returned in `cut`. Text
 * inside an element that matches `skip` is not looked at. With `parts`, an underscore and a dot
 * end a word too: a code token (`public_directory`, `crm.user`) may break after them, and each
 * part of it must stay whole.
 */
async function brokenWords(
  page: import("@playwright/test").Page,
  selector: string,
  allowWide = false,
  skip = "",
  parts = false,
) {
  await settle(page);
  return page.evaluate(
    ({ sel, allowWide, skip, parts }) => {
      const cut: string[] = [];
      const wideWords: string[] = [];
      let wide = 0;
      for (const el of document.querySelectorAll(sel)) {
        const own = getComputedStyle(el);
        const room =
          (el as HTMLElement).clientWidth -
          parseFloat(own.paddingInlineStart) -
          parseFloat(own.paddingInlineEnd);
        const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          if (skip && n.parentElement?.closest(skip)) continue;
          const re = parts ? /[^\s­_.-]+[_.-]?/g : /[^\s­-]+-?/g;
          for (let m = re.exec(n.textContent ?? ""); m; m = re.exec(n.textContent ?? "")) {
            const r = document.createRange();
            r.setStart(n, m.index);
            r.setEnd(n, m.index + m[0].length);
            let rects = [...r.getClientRects()].filter((x) => x.width > 0);
            // A word that follows a soft hyphen at which the line broke: the browser reports the hyphen
            // it drew at the end of the line above as the first rectangle of the word. That hyphen is not
            // part of the word, which stands whole on the next line. It is told by its width (the width
            // of a hyphen in the same font) and by lying on the line above.
            if (n.textContent?.[m.index - 1] === "­" && rects.length > 1) {
              const hy = document.createElement("span");
              hy.style.cssText = "position:absolute;visibility:hidden;white-space:nowrap";
              hy.textContent = "-";
              n.parentElement!.appendChild(hy);
              const hyphen = hy.getBoundingClientRect().width;
              hy.remove();
              if (Math.abs(rects[0]!.width - hyphen) < 1.5 && rects[0]!.top < rects[1]!.top - 3)
                rects = rects.slice(1);
            }
            const tops = rects.map((x) => x.top);
            if (tops.length < 2 || Math.max(...tops) - Math.min(...tops) <= 3) continue;
            // Two lines: is the word wider than the box it sits in?
            const probe = document.createElement("span");
            probe.style.cssText =
              "position:absolute;visibility:hidden;white-space:nowrap;hyphens:manual;overflow-wrap:normal;word-break:normal";
            probe.textContent = m[0];
            n.parentElement!.appendChild(probe);
            const natural = probe.getBoundingClientRect().width;
            probe.remove();
            // clientWidth is rounded to a whole pixel: a word within half a pixel of the box is as good as wider.
            if (allowWide && natural > room - 0.5) {
              wide++;
              wideWords.push(m[0]);
            } else cut.push(`${m[0]} (${Math.round(natural)} px in ${Math.round(room)} px)`);
          }
        }
      }
      return { cut, wide, wideWords };
    },
    { sel: selector, allowWide, skip, parts },
  );
}

/**
 * A page of the site in a browser whose own text-size setting is `percent` of the default (what a
 * visitor who has chosen larger text gets: rem units and rem media queries both scale, which a
 * style rule on the root element does not do). The caller closes the context.
 */
async function pageWithTextSize(
  browser: import("@playwright/test").Browser,
  percent: number,
  viewport = { width: 320, height: 900 },
) {
  const context = await browser.newContext({ viewport, colorScheme: "light", locale: "en-US" });
  const page = await context.newPage();
  const cdp = await context.newCDPSession(page);
  await cdp.send("Page.setFontSizes", {
    fontSizes: { standard: Math.round((16 * percent) / 100), fixed: 13 },
  });
  return { page, context };
}

test.describe("website without JavaScript", () => {
  test.use({ javaScriptEnabled: false });

  test("the CRM walkthrough links the same order, draft and approval guide in each language", async ({
    page,
  }) => {
    for (const [locale, m] of Object.entries(messages)) {
      const prefix = locale === "en" ? "" : `/${locale}`;
      const root = `${base()}${prefix}`;
      const guide = `${prefix}/docs/agents/mcp/`;
      await page.goto(`${root}/`);
      await expect(page).toHaveTitle(m.discovery.homeTitle);
      await expect(page.getByRole("link", { name: m.discovery.mcp, exact: true })).toHaveAttribute(
        "href",
        guide,
      );
      await page.goto(`${root}/apps/crm/`);
      await expect(page).toHaveTitle(`${m.discovery.crmTitle} | obop`);
      await expect(page.locator("main h1")).toHaveText(m.discovery.headline);
      const example = page.locator(".crm-example");
      await expect(example.locator("dl")).toHaveCount(2);
      const [order, draft] = await example.locator("dl").allTextContents();
      expect(order).toContain("€800");
      expect(order).toBe(draft);
      const trial = example.getByRole("link", { name: m.discovery.trial, exact: true });
      await expect(trial).toHaveAttribute("href", "/app/");
      await expect(trial).toHaveAttribute("target", "_self");
      await expect(example.getByRole("link", { name: m.discovery.cost })).toHaveAttribute(
        "href",
        `${prefix}/pricing/`,
      );
      await expect(example.locator(".crm-links a").last()).toHaveAttribute("href", guide);
      await page.goto(`${base()}${guide}`);
      await expect(page.locator("main")).toContainText("invoice__post");
      await expect(page.locator("main")).toContainText("approval_required");
      await expect(page.locator(`main a[href="${prefix}/apps/crm/#lead-to-invoice"]`)).toHaveCount(
        1,
      );
    }
  });

  test("the home page is real HTML: headline, 30 apps, FAQ, pricing, no framework script", async ({
    page,
    request,
  }) => {
    const html = await (await request.get(`${base()}/`)).text();
    expect(html).toContain("One business.");
    expect(html).not.toMatch(/<script[^>]+type="module"[^>]+\/assets\//);

    await page.goto(`${base()}/`);
    await expect(page.getByRole("heading", { level: 1 })).toContainText("One platform.");
    await expect(page.locator("#apps .app")).toHaveCount(30);
    await expect(page.locator("#apps .app.live")).toHaveCount(9);
    await expect(page.locator("#apps .app.market")).toHaveCount(21);
    await expect(
      page.getByText(
        "Planned prices per instance and month, excluding VAT. Hosting is not offered or charged yet.",
      ),
    ).toBeVisible();
    const plans = servers(messages.en);
    await expect(page.locator("#pricing dt span")).toHaveText(plans.map((plan) => plan.name));
    await expect(page.locator("#pricing dd span")).toHaveText(
      plans.flatMap((plan) => plan.offers.map((o) => o.label + " " + o.price)),
    );
    await expect(page.locator("#faq details")).toHaveCount(8);
    await page.locator("#faq summary").first().click();
    await expect(page.locator("#faq details").first()).toHaveJSProperty("open", true);
  });

  test("Observability links from the catalogue to working setup instructions", async ({ page }) => {
    await page.goto(`${base()}/apps/`);
    await page.locator("main a[href='/apps/observability/']").click();
    await page.locator("main a[href='/docs/observability/']").first().click();
    await expect(page.locator("main h1")).toHaveText("Observability");
    await expect(page.locator("main")).toContainText("obopObserve.gauge");
    await expect(page.locator("main")).toContainText("observability.manager");
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.locator("main .shot img")).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
      390,
    );
  });

  test("the apps index is a simple store: seven tiles, 23 rows, no filters, no jargon", async ({
    page,
  }) => {
    const s = messages.en.apps.store;
    // One short plain sentence: no numbers, at most 14 words.
    expect(messages.en.apps.lead.split(/\s+/).length).toBeLessThanOrEqual(14);

    await page.goto(`${base()}/apps/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Apps");
    await expect(page.locator(".store-lead")).toHaveText(messages.en.apps.lead);
    expect(await page.locator(".store-head").innerText()).not.toMatch(/\d/);

    // The built-in apps as tiles, the marketplace apps as rows grouped by category; every tile and
    // row is one link to the app's own page.
    await expect(page.locator("main").getByRole("heading", { level: 2 })).toHaveText([
      s.ready,
      s.more,
    ]);
    await expect(page.locator("main .store-tile")).toHaveCount(7);
    await expect(page.locator("main .store-row")).toHaveCount(23);
    await expect(page.locator("main a[href^='/apps/']")).toHaveCount(30);
    await expect(page.locator("main .store-tile").first()).toHaveAttribute("href", "/apps/crm/");
    // The seven tile taglines are plain words, not a list of nouns from the manifests.
    await expect(page.locator("main .store-tile .store-tag")).toHaveText([
      messages.en.apps.taglines["crm"]!,
      messages.en.apps.taglines["sales"]!,
      messages.en.apps.taglines["invoicing"]!,
      messages.en.apps.taglines["product"]!,
      messages.en.apps.taglines["base"]!,
      messages.en.apps.taglines["observability"]!,
      messages.en.apps.taglines["connectors"]!,
    ]);
    // A row opens a page, so it ends in a chevron, not in a "Get" pill that would promise an install.
    await expect(page.locator("main .store-row .store-chev")).toHaveCount(23);
    await expect(page.locator("main .store-get")).toHaveCount(0);
    expect(await page.locator("main h3").allTextContents()).toEqual(
      Object.values(messages.en.apps.categories).filter((c) => c !== "Foundation"),
    );

    // No filters, counts or status pills, and none of the technical words.
    await expect(page.locator("main input, main fieldset, main .status")).toHaveCount(0);
    const text = (await page.locator("main").innerText()).toLowerCase();
    for (const word of ["models", "fields", "data class", "workflow", "agent"])
      expect(text, word).not.toContain(word);

    await page.locator("main .store-row", { hasText: "Helpdesk" }).click();
    await expect(page).toHaveURL(`${base()}/apps/helpdesk/`);
  });

  test("the home page groups apps by use and filters by installation status", async ({ page }) => {
    await page.goto(`${base()}/`);
    await expect(page.locator("#apps .picker-group h3")).toHaveCount(7);
    await page.locator('#apps label[for="st-live"]').click();
    await expect(page.locator("#apps .app:visible")).toHaveCount(9);
    await expect(page.locator('#apps [data-sample="equipment"]')).toBeVisible();
    await expect(page.locator('#apps [data-sample="inventory"]')).toBeHidden();
    await expect(page.locator("#apps .picker-group:visible")).toHaveCount(1);
    await page.locator('#apps label[for="st-market"]').click();
    await expect(page.locator("#apps .app:visible")).toHaveCount(21);
    await expect(page.locator('#apps [data-sample="equipment"]')).toBeHidden();
    await expect(page.locator('#apps [data-sample="inventory"]')).toBeVisible();
    await expect(page.locator("#apps .picker-group:visible")).toHaveCount(5);
    await page.locator('#apps label[for="st-all"]').click();
    await expect(page.locator("#apps .app:visible")).toHaveCount(30);
    await expect(page.locator("#apps .picker-group:visible")).toHaveCount(7);
  });

  test("a built-in app page is laid out like a store page, with the technical detail folded", async ({
    page,
  }) => {
    const s = messages.en.apps.store;
    await page.goto(`${base()}/apps/invoicing/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Invoicing");

    // The hero: the name, one line and one primary button; a built-in app comes with obop, so the
    // button leads to Getting started. There is no category line under the tagline (one more small
    // line before the button): the category is a row of the Information list.
    await expect(page.locator(".app-tagline")).toHaveText(messages.en.apps.taglines["invoicing"]!);
    await expect(page.locator(".app-category")).toHaveCount(0);
    await expect(page.locator(".app-hero-text > *")).toHaveCount(3); // the name, the line, the button
    await expect(page.locator(".app-info dt", { hasText: s.category })).toHaveCount(1);
    await expect(page.locator(".app-info dd", { hasText: "Finance" })).toHaveCount(1);
    const primary = page.locator(".app-hero .app-primary");
    await expect(primary).toHaveText(s.open);
    await expect(primary).toHaveAttribute("href", "/docs/getting-started/");
    await expect(page.locator("main .app-primary")).toHaveCount(1);

    // The facts strip: four cells, from the manifest only.
    const a = messages.en.apps;
    await expect(page.locator(".app-facts dt")).toHaveText([
      a.meta.maturity,
      a.meta.version,
      s.worksWith,
      a.meta.license,
    ]);
    // What it works with is a count (the names are the "Works with" section below the strip).
    await expect(page.locator(".app-facts dd")).toHaveText([
      "Stable",
      "0.2.8",
      "2 apps",
      "AGPL-3.0-only",
    ]);
    await expect(page.locator("#works-with ~ .app-icons a")).toHaveText(["Contacts", "Sales"]);

    // The sections, in order; a marketplace app has a "Get" section where a built-in app has none.
    // The order is the one it was. (The headings of "Information" and "For developers" are now the
    // labels of two rows, inside a <summary>, so they are found by the page and not as children of a
    // section.)
    await expect(page.locator("main .app-page h2")).toHaveText([
      a.h.purpose,
      s.canDo,
      s.keeps,
      s.safe,
      s.worksWith,
      s.info,
      s.developers,
      a.h.related,
    ]);
    // The one large sentence has no heading drawn above it; the heading stays in the page for screen
    // readers and for old links to its id (a box of one pixel).
    const purposeHeading = page.locator("h2#what-it-is-for");
    await expect(purposeHeading).toHaveText(a.h.purpose);
    expect((await purposeHeading.boundingBox())!.width).toBeLessThanOrEqual(1);
    // What an AI agent may do and what needs a person is on the page without a tap, and so is what
    // the app keeps: neither is a row, and neither is inside any <details>.
    await expect(page.locator(".app-safe-what")).toBeVisible();
    await expect(page.locator(".app-safe li").first()).toBeVisible();
    await expect(page.locator("#keeps ~ .app-cards > .app-card").first()).toBeVisible();
    for (const sel of ["#safe-with-agents", ".app-safe-what", ".app-safe", "#keeps", "#can-do"])
      expect(
        await page.locator(sel).evaluate((el) => !!el.closest("details")),
        `${sel} is behind a tap`,
      ).toBe(false);
    // The two rows at the end are closed and hold their content in the page; a tap on a row's
    // heading opens it, without script, and an open row is drawn differently from a closed one (the
    // chevron turns: it is the only thing that tells the two apart).
    const rows = page.locator("main .app-rows > section > details.app-row");
    await expect(rows).toHaveCount(2);
    for (const row of await rows.all()) await expect(row).toHaveJSProperty("open", false);
    await expect(rows.locator("summary > h2")).toHaveText([s.info, s.developers]);
    await expect(page.locator(".app-info")).toBeHidden();
    const chevron = (id: string) =>
      page
        .locator(`details.app-row:has(#${id}) > summary`)
        .evaluate((el) => getComputedStyle(el, "::after").transform);
    // The chevron is drawn, not only declared: a pseudo-element keeps its `transform` even when it
    // has no content or no border, so the box and the line of it are read too.
    const drawn = (id: string) =>
      page.locator(`details.app-row:has(#${id}) > summary`).evaluate((el) => {
        const cs = getComputedStyle(el, "::after");
        return {
          content: cs.content,
          display: cs.display,
          width: parseFloat(cs.width),
          height: parseFloat(cs.height),
          line: parseFloat(cs.borderInlineEndWidth),
          colour: cs.borderInlineEndColor,
        };
      });
    for (const id of ["information", "for-developers"]) {
      const c = await drawn(id);
      expect(c.content, `#${id}: the chevron has content to draw`).not.toBe("none");
      expect(c.display, `#${id}: the chevron is not hidden`).not.toBe("none");
      expect(c.width, `#${id}: the chevron has a width`).toBeGreaterThan(4);
      expect(c.height, `#${id}: the chevron has a height`).toBeGreaterThan(4);
      expect(c.line, `#${id}: the chevron has a line`).toBeGreaterThanOrEqual(1);
      expect(c.colour, `#${id}: the line of the chevron is visible`).not.toBe("rgba(0, 0, 0, 0)");
    }
    const closed = await chevron("information");
    expect(closed, "a closed row has a chevron").not.toBe("none");
    expect(await chevron("for-developers"), "closed rows look alike").toBe(closed);
    await page.locator("#information").click();
    await expect(
      page.locator("details.app-row", { has: page.locator("#information") }),
    ).toHaveJSProperty("open", true);
    await expect(page.locator(".app-info")).toBeVisible();
    await expect
      .poll(() => chevron("information"), { message: "the chevron of an open row has turned" })
      .not.toBe(closed);
    expect(await chevron("for-developers"), "the other row is still closed").toBe(closed);
    // What it is for: the first sentence large, the rest small and quiet.
    await expect(page.locator(".app-purpose")).toHaveText(
      "Prepare invoices for your customers as drafts, then post each one: posting gives it its own number, in a yearly series with no gaps.",
    );
    await expect(page.locator(".app-purpose-rest")).toContainText(
      "Posting needs a person with the right permission",
    );
    // What you can do: one card per workflow action, with the approval mark where it is needed.
    // The thing it works on is part of the heading, so a list of headings tells the cards apart.
    const post = page.locator(".app-card", { hasText: "Post a draft invoice" });
    await expect(post.locator("h3")).toHaveText("Invoice Post");
    await expect(post.locator(".app-card-title")).toHaveText("Post");
    await expect(post).toContainText(s.needsApproval);
    await expect(
      page.locator(".app-card", { hasText: "Cancel a draft invoice" }),
    ).not.toContainText(s.needsApproval);
    await expect(page.locator(".app-safe li")).toHaveCount(1);
    await expect(page.locator(".app-info")).toContainText("SpaceCorps");
    // The information list speaks plainly: a version of obop, not a semver range; a built-in app
    // links to its module, not to the site's snapshot of the manifest.
    await expect(page.locator(".app-info")).toContainText(
      s.compatValue.replace("{version}", "0.2"),
    );
    await expect(page.locator(".app-info")).not.toContainText("^0.2");
    // A built-in app's version moves with obop itself, said so without the word "core".
    await expect(page.locator(".app-info")).toContainText(
      s.sameAsObop.replace("{version}", "0.2.8"),
    );
    await expect(page.locator(".app-info")).not.toContainText(/core/i);
    await expect(page.locator(".app-info dt", { hasText: s.source })).toBeVisible();
    await expect(
      page.locator(".app-info a", { hasText: "crates/modules/invoicing" }),
    ).toHaveAttribute("href", /\/tree\/main\/src\/crates\/modules\/invoicing$/);
    // A built-in app has no Get section: one quiet line under the facts strip says it is included.
    // It is not in the Information row: with that row closed it is the only place the visible page
    // says that the app needs no install.
    await expect(page.locator(".app-getbox")).toHaveCount(0);
    await expect(page.locator(".app-included")).toHaveCount(1);
    await expect(page.locator(".app-included")).toHaveText(s.included);
    await expect(page.locator(".app-included")).toBeVisible();
    expect(
      await page.locator(".app-included").evaluate((el) => !!el.closest("details")),
      "the line that says the app is included is behind a tap",
    ).toBe(false);
    expect(
      await page.evaluate(
        () =>
          !!(
            document
              .querySelector(".app-facts-box")!
              .compareDocumentPosition(document.querySelector(".app-included")!) &
              Node.DOCUMENT_POSITION_FOLLOWING &&
            document
              .querySelector(".app-included")!
              .compareDocumentPosition(document.querySelector(".app-purpose")!) &
              Node.DOCUMENT_POSITION_FOLLOWING
          ),
      ),
      "the line is between the facts strip and the purpose",
    ).toBe(true);

    // For developers: the second row. Its label is the heading, alone in the summary of a fold that
    // is present and closed, with everything technical inside it, one heading level below the
    // heading. (It was a heading with a pill that said "Show technical details", then "Hide technical
    // details": those two labels are no longer drawn, and the state is the chevron's, held above.)
    await expect(page.locator("h2#for-developers")).toHaveText(s.developers);
    const dev = page.locator("details#developers");
    await expect(dev).toHaveJSProperty("open", false);
    await expect(dev.locator("summary")).toHaveText(s.developers, { useInnerText: true });
    await expect(dev.locator("summary > h2#for-developers")).toHaveCount(1);
    // Nothing else is in the summary, so a reader that ignores the style sheet (a crawler, an agent,
    // a reader mode) gets the heading and no leftover label.
    expect(await dev.locator("summary").evaluate((el) => el.textContent?.trim())).toBe(
      s.developers,
    );
    const html = await (await page.request.get(`${base()}/apps/invoicing/`)).text();
    expect(html).not.toContain(s.developersShow);
    expect(html).not.toContain(s.developersHide);
    await expect(page.getByRole("heading", { level: 3, name: "Models" })).toBeHidden();
    await dev.locator("summary").click();
    await expect(dev).toHaveJSProperty("open", true);
    await expect
      .poll(() => chevron("for-developers"), { message: "its chevron has turned too" })
      .not.toBe(closed);
    await expect(page.getByRole("heading", { level: 3, name: "Models" })).toBeVisible();
    await expect(page.getByRole("cell", { name: "total_minor" })).toBeVisible();
    await expect(page.getByRole("cell", { name: "invoice.post" })).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "What agents can and cannot do" }),
    ).toBeVisible();
    await expect(page.getByText("It can only propose these steps")).toContainText("invoice.post");
    // The headings keep the ids they always had, so old links still land.
    for (const id of ["what-it-is-for", "models", "workflows", "install", "build-your-own"])
      await expect(page.locator(`#${id}`)).toHaveCount(1);
  });

  test("a marketplace app page gets: the button jumps to a plain install box", async ({ page }) => {
    const s = messages.en.apps.store;
    await page.goto(`${base()}/apps/helpdesk/`);
    const primary = page.locator(".app-hero .app-primary");
    await expect(primary).toHaveText(s.get);
    await expect(primary).toHaveAttribute("href", "#get");
    await primary.click();
    await expect(page).toHaveURL(/\/apps\/helpdesk\/#get$/);
    await expect(page.getByRole("heading", { level: 2, name: s.get })).toBeInViewport();
    // The box ends the jump with something to do: one plain sentence, the pill to Getting started
    // (how to run obop, whose Customize app has the Marketplace), and the command line, shown, with
    // what it needs.
    await expect(page.locator(".app-getbox > p").first()).toHaveText(s.getLead);
    const open = page.locator(".app-getbox a.app-pill");
    await expect(open).toHaveText(s.openObop);
    await expect(open).toHaveAttribute("href", "/docs/getting-started/");
    await expect(page.locator("main .app-primary")).toHaveCount(1); // the one button of the hero
    // The box follows the cards of "What you can do" and comes before everything else, so the
    // hero's button does not jump past the whole page (the box was the last thing before the
    // technical part).
    const order = await page.evaluate(() => {
      const before = (a: string, b: string) =>
        !!(
          document.querySelector(a)!.compareDocumentPosition(document.querySelector(b)!) &
          Node.DOCUMENT_POSITION_FOLLOWING
        );
      return { afterCards: before("#can-do", "#get"), beforeKeeps: before("#get", "#keeps") };
    });
    expect(order).toEqual({ afterCards: true, beforeKeeps: true });
    // The page actions share the same brand fill as the header trial button.
    const fill = (sel: string) =>
      page.locator(sel).evaluate((el) => {
        const cs = getComputedStyle(el);
        return { background: cs.backgroundColor, color: cs.color, border: cs.borderTopStyle };
      });
    expect(await fill(".app-getbox a.app-pill")).toEqual(await fill(".app-hero .app-primary"));
    await expect(page.locator(".app-hero .app-primary")).not.toBeInViewport();
    expect((await fill(".head-cta .btn.primary")).background).toEqual(
      (await fill(".app-getbox a.app-pill")).background,
    );
    await expect(page.locator(".app-getbox .app-or")).toHaveText(s.commandLine);
    await expect(page.locator(".app-getbox pre code")).toBeVisible();
    await expect(page.locator(".app-getbox pre code")).toHaveText(
      "obop modules install-from helpdesk",
    );
    await expect(page.locator(".app-getbox .fine")).toHaveText(s.getNote);
    await expect(page.locator(".app-getbox details")).toHaveCount(0);
    await expect(page.locator("details#developers")).toHaveJSProperty("open", false);
    await page.locator("details#developers summary").click();
    await expect(page.getByRole("cell", { name: "requester_email" })).toBeVisible();
    // The same command is also part of the folded technical detail.
    await expect(
      page.locator("pre code").filter({ hasText: "obop modules install-from helpdesk" }),
    ).toHaveCount(2);
  });

  test("an app without workflow actions says records are edited directly", async ({ page }) => {
    await page.goto(`${base()}/apps/products/`);
    await expect(page.locator(".app-direct")).toHaveText(messages.en.apps.store.directEdit);
    await expect(page.locator(".app-card h3")).toHaveText(["Product"]);
  });

  test("a translated app page speaks the page language and marks the English text", async ({
    page,
  }) => {
    const s = messages.de.apps.store;
    await page.goto(`${base()}/de/apps/helpdesk/`);
    await expect(page.locator(".app-hero .app-primary")).toHaveText(s.get);
    await expect(page.locator(".app-tagline")).toHaveText(messages.de.apps.taglines["helpdesk"]!);
    await expect(page.getByRole("heading", { level: 2, name: s.canDo })).toBeVisible();
    // The cards use the labels the product itself has in German; only the purpose is English,
    // marked as such, with one quiet line that says so.
    await expect(page.locator(".app-purpose")).toHaveAttribute("lang", "en");
    await expect(page.locator(".app-note")).toHaveText(s.purposeEnglish);
    await expect(page.locator(".app-card .app-card-title").first()).toHaveText("Übernehmen");
    // The one card that has plain words of its own in data/apps.ts (Helpdesk's "Response times") is
    // English and says so, in its heading and in its text; every other card is German.
    await expect(page.locator(".app-card [lang]")).toHaveCount(2);
    await expect(page.locator(".app-card", { has: page.locator("[lang=en]") })).toHaveCount(1);
    await expect(page.locator(".app-card", { has: page.locator("[lang=en]") })).toContainText(
      "Response times",
    );
    await expect(page.locator("h2#for-developers")).toHaveText(s.developers);
    await expect(page.locator("details#developers > summary")).toHaveText(s.developers, {
      useInnerText: true,
    });
    // Field descriptions in the technical tables are English and say so.
    await expect(page.locator("details#developers td span[lang=en]").first()).toBeAttached();
    // The note that says so comes right under the heading, before the English it explains.
    expect(
      await page.evaluate(
        () => document.querySelector(".app-note")!.nextElementSibling?.className ?? "",
      ),
    ).toBe("app-purpose");
    await page.goto(`${base()}/de/apps/crm/`);
    await expect(page.locator(".app-hero .app-primary")).toHaveText(s.open);
    await expect(page.locator(".app-hero .app-primary")).toHaveAttribute(
      "href",
      "/de/docs/getting-started/",
    );
  });

  test("a translated page calls an app what the product calls it in that language", async ({
    page,
    request,
  }) => {
    // The names are the ones in packages/labels (D52), so the site and the product agree; the URL,
    // the icon and the English names on the English pages do not change.
    await page.goto(`${base()}/sv/apps/`);
    await expect(page.locator(".store-tile .store-name")).toHaveText([
      "CRM",
      "Försäljning",
      "Fakturering",
      "Produkter",
      "Kontakter",
      "Övervakning",
      "Kopplingar",
    ]);
    await expect(page.locator(".store-row", { hasText: "Kundtjänst" })).toHaveAttribute(
      "href",
      "/sv/apps/helpdesk/",
    );
    await page.goto(`${base()}/sv/apps/helpdesk/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Kundtjänst");
    await expect(page).toHaveTitle(/^Kundtjänst: /);
    await page.goto(`${base()}/de/apps/field-service/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(DE_FIELD_SERVICE);
    // Who it works with, the related apps and the copy say the same names; the strip counts them.
    const works = await page.locator("#works-with ~ .app-icons a").count();
    expect(works).toBeGreaterThan(1);
    await expect(page.locator(".app-facts dd").nth(2)).toHaveText(
      messages.de.apps.store.worksCount.other.replace("{n}", String(works)),
    );
    await expect(
      page.locator("#works-with ~ .app-icons a[href='/de/apps/contacts/']"),
    ).toContainText("Kontakte");
    const md = await (await request.get(`${base()}/de/apps/field-service.md`)).text();
    expect(md).toContain("[Kontakte](/de/apps/contacts/)");
    // The English page keeps the English names.
    await page.goto(`${base()}/apps/field-service/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Field Service");
  });

  // What the page shows is checked against the manifest read straight from the TOML file, not
  // through the site's own loader: the cards, the folds, the facts, the safe lines, the icons.
  // `kept` is the number of action cards and of model cards that have `keep` in data/apps.ts (the
  // manifest cannot say it: Connectors' Test step and its Transfer log).
  for (const app of [
    { slug: "accounting", file: "packages/accounting.toml", builtin: false, kept: [0, 0] },
    {
      slug: "connectors",
      file: "web/apps/site/data/builtin/connectors.toml",
      builtin: true,
      kept: [1, 1],
    },
  ] as const) {
    test(`the ${app.slug} page shows what its manifest says`, async ({ page }) => {
      const s = messages.en.apps.store;
      const toml = readFileSync(join(workspace, app.file), "utf8");
      const actionBlocks = toml
        .split(/^\s*\[\[model\.action\]\]/m)
        .slice(1)
        .map((b) => b.split(/\n\s*\[/)[0]!);
      const fieldBlocks = toml
        .split(/^\s*\[\[model\.field\]\]/m)
        .slice(1)
        .map((b) => b.split(/\n\s*\[/)[0]!);
      const models = (toml.match(/^\[\[model\]\]/gm) ?? []).length;
      const approvals = actionBlocks.filter((b) => /^\s*approval\s*=\s*true/m.test(b)).length;
      const withheldClass =
        /^\s*class\s*=\s*"(financial|confidential_hr|special_category|secret)"/m;
      const masked = fieldBlocks.some(
        (b) => /^\s*personal_data\s*=\s*true/m.test(b) && !withheldClass.test(b),
      );
      // The kinds of detail the manifest withholds: its data classes, in the order of the table.
      const withheldClasses = new Set(
        fieldBlocks.flatMap((b) => {
          const c = withheldClass.exec(b)?.[1];
          return c ? [c] : [];
        }),
      );
      const withheld = withheldClasses.size > 0;
      // A money field that an AI agent reads in clear (its class is none and it is not personal data):
      // only then does the withheld line add that a price or a total is shown. Neither of these two
      // manifests has one (every amount in Accounting is financial, and Connectors has none).
      const moneyInClear = fieldBlocks.some(
        (b) =>
          /^\s*kind\s*=\s*"money"/m.test(b) &&
          !withheldClass.test(b) &&
          !/^\s*personal_data\s*=\s*true/m.test(b),
      );
      expect(moneyInClear, `${app.slug}: no amount in clear`).toBe(false);
      const version = /^version\s*=\s*"([^"]+)"/m.exec(toml)![1]!;
      // The word is the file's own, for a built-in app too (its snapshot says stable, as the Rust does).
      const maturity = /^maturity\s*=\s*"([^"]+)"/m.exec(toml)![1]!;
      if (app.builtin) expect(maturity, "the Connectors snapshot says stable").toBe("stable");
      const deps = [
        ...(/^depends\s*=\s*\[([^\]]*)\]/m.exec(toml)?.[1] ?? "").matchAll(/"([^"]+)"/g),
      ].map((m) => m[1]!);
      for (const m of /\[module\.dependencies\]\n((?:[a-z_]+\s*=.*\n?)*)/
        .exec(toml)?.[1]
        ?.matchAll(/^([a-z_]+)\s*=/gm) ?? [])
        deps.push(m[1]!);
      const names: Record<string, string> = { base: "Contacts" };

      await page.goto(`${base()}/apps/${app.slug}/`);
      // Facts: maturity, version, who it works with, licence.
      const cap = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);
      const license = /^license\s*=\s*"([^"]+)"/m.exec(toml)![1]!;
      const dd = await page.locator(".app-facts dd").allTextContents();
      expect(dd[0]).toBe(cap(maturity));
      expect(dd[1]).toBe(version);
      expect(dd[2]).toBe(
        deps.length
          ? (deps.length === 1 ? s.worksCount.one : s.worksCount.other).replace(
              "{n}",
              String(deps.length),
            )
          : s.standalone,
      );
      // The names of those apps are the icons of "Works with", in the manifest's order.
      if (deps.length)
        await expect(page.locator("#works-with ~ .app-icons a")).toHaveText(
          deps.map((d) => names[d] ?? cap(d)),
        );
      expect(dd[3]).toBe(license);
      // What you can do: one card per action, the approval mark exactly where the manifest says,
      // and the cards beyond the ones that are shown folded with a label that counts and names them
      // (a fold is only made for two cards or more).
      const can = page.locator("section", { has: page.locator("h2#can-do") });
      await expect(can.locator(".app-card")).toHaveCount(actionBlocks.length);
      await expect(can.locator(".app-card-note")).toHaveCount(approvals);
      // Every marked card says it in a few plain words next to the icon: an icon alone tells a
      // reader nothing. (The last span of a note holds the words; the first holds the icon.) The
      // words are drawn, not left to screen readers, and without a tap: no marked card is in the
      // fold, so each one has a box while every fold is still closed.
      const words = can.locator(".app-card-note > span:last-child");
      await expect(words).toHaveText(Array(approvals).fill(s.needsApproval));
      await expect(can.locator(".app-more .app-card-note")).toHaveCount(0);
      await expect(can.locator(".app-more[open]")).toHaveCount(0);
      for (const w of await words.all()) {
        const box = await w.boundingBox();
        expect(box, "the approval words of a card are drawn").not.toBeNull();
        expect(box!.width, "the approval words of a card are drawn").toBeGreaterThan(40);
      }
      // Every marked card (the approval mark, or `keep` in data/apps.ts, counted in `app.kept`) is
      // shown, and so are the first three of the others while fewer than three cards are marked, or
      // the first one of the others from three marked cards on; a card that would be alone in the
      // fold is shown too.
      const folded = (n: number, marked: number) => {
        const rest = n - marked - (marked >= 3 ? 1 : 3);
        return rest < 2 ? 0 : rest;
      };
      const foldedActions = folded(actionBlocks.length, approvals + app.kept[0]);
      expect(foldedActions, `${app.slug}: its actions are folded`).toBeGreaterThan(0);
      await expect(can.locator(".app-more > summary")).toHaveText(
        s.showMoreActions.replace("{n}", String(foldedActions)),
      );
      await expect(can.locator(".app-more .app-card")).toHaveCount(foldedActions);
      // What it keeps: one card per model, three shown, the others in a fold of the same kind (one
      // tap, as for the actions).
      const keeps = page.locator("section", { has: page.locator("h2#keeps") });
      await expect(keeps.locator(".app-card")).toHaveCount(models);
      const foldedModels = folded(models, app.kept[1]);
      expect(foldedModels, `${app.slug}: what it keeps is folded`).toBeGreaterThan(0);
      await expect(keeps.locator(".app-more > summary")).toHaveText(
        s.showMoreKeeps.replace("{n}", String(foldedModels)),
      );
      // Open: the marked cards and three others (one other beside three or more marked cards).
      await expect(keeps.locator("ul.app-cards").first().locator(".app-card")).toHaveCount(
        app.kept[1] + (app.kept[1] >= 3 ? 1 : 3),
      );
      // AI agents and this app: the sentence that says what an AI agent is, then exactly the lines the
      // manifest earns.
      const kinds = (["financial", "confidential_hr", "special_category", "secret"] as const)
        .filter((c) => withheldClasses.has(c))
        .map((c) => s.safeKinds[c]);
      const lines = [
        ...(masked ? [s.safeMasked] : []),
        ...(withheld
          ? [
              [
                s.safeWithheld.replace(
                  "{list}",
                  new Intl.ListFormat("en", { style: "long", type: "conjunction" }).format(kinds),
                ),
                ...(moneyInClear ? [s.safeMoneyClear] : []),
              ].join(" "),
            ]
          : []),
        approvals ? s.safeApprove : s.safeApproveNone,
      ];
      await expect(page.locator(".app-safe li")).toHaveText(lines);
      await expect(page.locator("#safe-with-agents")).toHaveText(s.safe);
      await expect(page.locator("#safe-with-agents + .app-safe-what + .app-safe")).toHaveCount(1);
      await expect(page.locator(".app-safe-what")).toHaveText(s.safeWhat);
      // Said out loud for the two pages: what each withholds, and nothing it does not.
      if (app.slug === "accounting")
        expect(lines).toContain(
          "AI agents never see the fields marked as sensitive. In this app: sensitive financial details.",
        );
      if (app.slug === "connectors")
        expect(lines).toContain(
          "AI agents never see the fields marked as sensitive. In this app: secrets (such as sign-in details).",
        );
      // Works with: a link for each dependency that is an app of its own.
      if (deps.includes("base"))
        await expect(
          page.locator("#works-with ~ .app-icons a[href='/apps/contacts/']"),
        ).toHaveCount(1);
      await expect(page.locator("main .app-primary")).toHaveAttribute(
        "href",
        app.builtin ? "/docs/getting-started/" : "#get",
      );
    });
  }

  test("what it is for: a short large lead, and a long rest folds", async ({ page }) => {
    const s = messages.en.apps.store;
    // The large lead is one short sentence, in plain words (the colon cut is a unit test).
    await page.goto(`${base()}/apps/hr/`);
    await expect(page.locator(".app-purpose")).toHaveText(
      "A register of employees, departments and leave requests, with strict rules about who sees what.",
    );
    await expect(page.locator(".app-purpose-rest")).toContainText(
      "Pay, bank details and national ID number",
    );
    await expect(page.locator(".app-read")).toHaveCount(0);
    // A rest that is a wall of text sits under "Read more", closed, and is still in the page.
    await page.goto(`${base()}/apps/connectors/`);
    const read = page.locator("details.app-read");
    await expect(read).toHaveJSProperty("open", false);
    await expect(read.locator("summary")).toHaveText(s.readMore);
    // The first sentence of the rest is the caveat of the page and is always shown; the others fold.
    await expect(page.locator(".app-purpose ~ .app-purpose-rest")).toHaveText(
      "These are technical controls that support GDPR compliance, not legal advice or a certification.",
    );
    await expect(page.locator(".app-purpose ~ .app-purpose-rest")).toBeVisible();
    await expect(read.locator(".app-purpose-rest")).toBeHidden();
    expect(await page.locator(".app-purpose").innerText()).toBe(
      "Connect your other tools to obop, with privacy controls built in.",
    );
    await read.locator("summary").click();
    await expect(read.locator(".app-purpose-rest")).toContainText("Article 30");
    // The Markdown copy says the whole purpose as one paragraph, as the page does.
    const md = await (await page.request.get(`${base()}/apps/hr.md`)).text();
    expect(md).toContain(
      "who sees what. Pay, bank details and national ID number are visible to HR managers only",
    );
  });

  test("the first sentence is plain words, and what is technical sits under For developers", async ({
    page,
    request,
  }) => {
    // The large first sentence of every page is for a person who does not build software: none of
    // the words of apps/site/scripts/lib/plain.ts is in it (nor in the quiet paragraph under it, nor
    // in the cards that are shown, nor in the lines about AI agents). What was left out is the
    // first paragraph of the technical part, in the page and in the Markdown copy. The list is the
    // one the unit tests read, so the two cannot differ.
    // The rule can fail: a text with such words in it is found.
    expect(technicalIn("a hash and a payload")).not.toBeNull();
    expect(technicalIn("Keep track of possible sales.")).toBeNull();
    // Every word the rule lists is found by its own example (the unit test pins the list itself).
    expect(TECHNICAL.length).toBeGreaterThanOrEqual(23);
    for (const { word, example } of TECHNICAL)
      expect(technicalIn(example), `the rule must find "${word}" in "${example}"`).not.toBeNull();
    for (const slug of [
      "dashboards",
      "sign",
      "connectors",
      "invoicing",
      "products",
      "contacts",
      "ecommerce",
      "accounting",
      "pos",
      "email-marketing",
    ]) {
      await page.goto(`${base()}/apps/${slug}/`);
      const lead = await page.locator(".app-purpose").innerText();
      expect(technicalIn(lead), `${slug} lead: ${lead}`).toBeNull();
      expect(lead.split(/\s+/).length, `${slug} lead length`).toBeLessThanOrEqual(25);
      // One sentence: the caveat of Email Marketing ("obop does not send the emails itself") was once
      // a second sentence in the large type, because the splitter ends a sentence before a capital.
      expect(lead.match(/[.!?](?=\s|$)/g), `${slug} lead is one sentence: ${lead}`).toHaveLength(1);
      // Open the fold, where there is one: the rest is what sits in it.
      const fold = page.locator("details.app-read > summary");
      if (await fold.count()) await fold.click();
      const rests = await page.locator(".app-purpose-rest").allInnerTexts();
      const rest = rests.join(" ");
      expect(technicalIn(rest), `${slug} rest: ${rest}`).toBeNull();
      // The cards that are shown, and the sentence and the lines about AI agents.
      const actions = await page.locator("#can-do ~ .app-cards > .app-card").allInnerTexts();
      const kept = await page.locator("#keeps ~ .app-cards > .app-card").allInnerTexts();
      const cards = [...actions, ...kept];
      for (const card of cards)
        expect(technicalIn(card.replace(/\s+/g, " ")), `${slug} card: ${card}`).toBeNull();
      const lines = await page.locator(".app-safe li").allInnerTexts();
      for (const line of lines) expect(technicalIn(line), `${slug} safe line: ${line}`).toBeNull();
      const what = await page.locator(".app-safe-what").innerText();
      expect(technicalIn(what), `${slug} safe sentence: ${what}`).toBeNull();
      // None of these reads is empty: text that is not drawn (inside a closed fold, or hidden) reads
      // as "", and the rule finds nothing in "", so a check of text nobody can see would always pass.
      // Every page has a card for what it keeps and a line about AI agents; an app has cards for what
      // it can do, or the one line that says records are edited directly.
      expect(kept.length, `${slug}: cards for what it keeps`).toBeGreaterThan(0);
      expect(lines.length, `${slug}: lines about AI agents`).toBeGreaterThan(0);
      expect(
        actions.length + (await page.locator(".app-direct").count()),
        `${slug}: cards for what it can do, or the line that there are none`,
      ).toBeGreaterThan(0);
      for (const [name, text] of [
        ["lead", lead],
        ["safe sentence", what],
        ...rests.map((t) => ["rest", t] as const),
        ...cards.map((t) => ["card", t] as const),
        ...lines.map((t) => ["safe line", t] as const),
      ] as const)
        expect(text.trim().length, `${slug} ${name}: read as empty`).toBeGreaterThan(0);
    }
    // The rule about empty reads can fail: the text of a closed fold reads as empty.
    await page.goto(`${base()}/apps/accounting/`);
    expect(
      (await page.locator("#keeps ~ .app-more .app-card").allInnerTexts()).join("").trim(),
      "a card in a closed fold reads as empty",
    ).toBe("");
    expect(
      await page.locator("#keeps ~ .app-more .app-card").count(),
      "and there are such cards",
    ).toBeGreaterThan(1);
    // The page the review named first: the dashboards sentence says what a person gets.
    await page.goto(`${base()}/apps/dashboards/`);
    await expect(page.locator(".app-purpose")).toHaveText(
      "Build dashboards that show your numbers as charts and tables.",
    );
    // The technical sentence is in the fold, closed until it is opened, and in the Markdown copy
    // under "For developers" only.
    const dev = page.locator("details#developers");
    await expect(dev).toContainText("The package never runs a query");
    await expect(dev.getByText("The package never runs a query")).toBeHidden();
    await dev.locator("summary").click();
    await expect(dev.getByText("The package never runs a query")).toBeVisible();
    const md = await (await request.get(`${base()}/apps/dashboards.md`)).text();
    const at = md.indexOf(`## ${messages.en.apps.store.developers}`);
    expect(md.slice(at)).toContain("The package never runs a query");
    expect(md.slice(0, at)).not.toContain("The package never runs a query");
  });

  test("an experimental app says in one plain line that it is still being tested", async ({
    page,
    request,
  }) => {
    const s = messages.en.apps.store;
    // The five apps whose manifest says "experimental" have the line under the facts strip, drawn
    // and in reading order right after it; the stable and beta ones do not.
    const experimental = ["manufacturing", "field-service", "pos", "sign", "dashboards"];
    for (const slug of [...experimental, "invoicing", "helpdesk", "crm", "accounting"]) {
      await page.goto(`${base()}/apps/${slug}/`);
      const maturity = await page.locator(".app-facts dd").first().innerText();
      const note = page.locator(".app-experimental");
      if (experimental.includes(slug)) {
        expect(maturity, slug).toBe(messages.en.apps.meta.maturities.experimental);
        await expect(note, slug).toHaveText(s.experimentalNote);
        await expect(note, `${slug}: the line is drawn`).toBeVisible();
        const order = await page.evaluate(() => {
          const strip = document.querySelector(".app-facts-box")!;
          const line = document.querySelector(".app-experimental")!;
          return strip.nextElementSibling === line;
        });
        expect(order, `${slug}: the line follows the strip`).toBe(true);
        const md = await (await request.get(`${base()}/apps/${slug}.md`)).text();
        expect(md, slug).toContain(s.experimentalNote);
      } else {
        expect(maturity, slug).not.toBe(messages.en.apps.meta.maturities.experimental);
        await expect(note, slug).toHaveCount(0);
      }
    }
    // In every language, from the language's own words.
    for (const locale of Object.keys(messages).filter((l) => l !== "en")) {
      await page.goto(`${base()}/${locale}/apps/manufacturing/`);
      await expect(page.locator(".app-experimental")).toHaveText(
        (messages as Record<string, typeof messages.en>)[locale]!.apps.store.experimentalNote,
      );
    }
  });

  test("the seven built-in apps say Stable on every surface, in every language, and none of them says Beta", async ({
    page,
    request,
  }) => {
    // The owner's ruling of 2026-11-10: the built-in apps show the maturity their snapshots and the Rust
    // code say (stable), not the word the loader once forced. The pages as built: the strip, the
    // information list, the text of the page (the folded technical part included), the structured
    // data, the descriptions, the Markdown copy, the index and llms-full.txt. (The footer of every page,
    // the home page pill and FAQ and llms.txt now say that obop is below version 1.0; they are outside
    // the main content of these pages, which is what this test reads.)
    const slugs = [
      "contacts",
      "products",
      "crm",
      "sales",
      "invoicing",
      "observability",
      "connectors",
    ];
    for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
      const m = messages[locale].apps;
      const prefix = locale === "en" ? "" : `/${locale}`;
      const beta = new RegExp(`(?<!\\p{L})${m.meta.maturities.beta}(?!\\p{L})`, "iu");
      // The rule can fail: the language's own word for beta is found, and "Betalning" is not it.
      expect(`Maturity: ${m.meta.maturities.beta}`).toMatch(beta);
      expect(`Maturity: ${m.meta.maturities.stable}`).not.toMatch(beta);
      // The Markdown copies are fetched together, while the pages are read: one after the other they
      // added up past the limit of a request on a loaded machine (U65).
      const copies = new Map(
        slugs.map((slug) => [
          slug,
          request.get(`${base()}${prefix}/apps/${slug}.md`).then((r) => r.text()),
        ]),
      );
      for (const slug of slugs) {
        const where = `${locale} ${slug}`;
        await page.goto(`${base()}${prefix}/apps/${slug}/`, { waitUntil: "domcontentloaded" });
        await expect(page.locator(".app-facts dd").first(), where).toHaveText(
          m.meta.maturities.stable,
        );
        await expect(
          page.locator(".app-info > div", { hasText: m.meta.maturity }).locator("dd").first(),
          where,
        ).toHaveText(m.meta.maturities.stable);
        const text = await page.locator("main").evaluate((el) => el.textContent ?? "");
        expect(text, `${where}: the page text`).not.toMatch(beta);
        const data = await page
          .locator(
            'script[type="application/ld+json"], meta[name="description"], meta[property="og:description"]',
          )
          .evaluateAll((els) =>
            els.map((el) => (el.tagName === "META" ? el.getAttribute("content") : el.textContent)),
          );
        expect(data.join(" "), `${where}: structured data and descriptions`).not.toMatch(beta);
        const md = await copies.get(slug)!;
        expect(md, `${where}: the Markdown copy`).not.toMatch(beta);
        expect(md, where).toContain(`**${m.meta.maturity}:** ${m.meta.maturities.stable}`);
      }
      // The index: the tiles and rows name no maturity, and its lead no longer says "still in beta".
      await page.goto(`${base()}${prefix}/apps/`, { waitUntil: "domcontentloaded" });
      expect(await page.locator("main").evaluate((el) => el.textContent ?? ""), locale).not.toMatch(
        beta,
      );
      expect(
        await (await request.get(`${base()}${prefix}/apps.md`)).text(),
        `${locale} apps.md`,
      ).not.toMatch(beta);
    }
    // llms-full.txt: the seven English sections say Stable once in the strip, once in the information
    // list and once in the technical table.
    const sections = (await (await request.get(`${base()}/llms-full.txt`)).text())
      .split("\n\n---\n\n")
      .filter((section) => section.includes("\n## What it is for\n"));
    const builtin = sections.filter((section) =>
      slugs.some((slug) => section.trimEnd().endsWith(`/apps/${slug}/`)),
    );
    expect(builtin, "the seven built-in sections of llms-full.txt").toHaveLength(7);
    for (const section of builtin) {
      expect(section.split("**Maturity:** Stable").length - 1).toBe(3);
      expect(section).not.toMatch(/(?<!\p{L})beta(?!\p{L})/iu);
    }
    // The marketplace apps keep their manifests' words: some are beta and some experimental.
    const maturities = new Set(
      sections.flatMap((section) =>
        [...section.matchAll(/\*\*Maturity:\*\* (\w+)/g)].map((x) => x[1]),
      ),
    );
    expect([...maturities].sort()).toEqual(["Beta", "Experimental", "Stable"]);
  });

  // The owner's ruling of 2026-11-10: the app pages say "AI agent", not "AI assistant", and each page
  // explains the word once. The word each language uses on its home page and in its docs; "asistente"
  // alone is also an attendee in the product's own Spanish labels of an appointment.
  const agent = {
    en: /\bAI agents?\b/,
    sv: /\bAI-agent(?:er)?\b/,
    de: /\bKI-Agent(?:en)?\b/,
    fr: /\bagents? IA\b/,
    pl: /\bagen(?:t|ci) AI\b/i,
    fi: /\btekoälyagentti|\btekoälyagentit/i,
    es: /\bagentes? de IA\b/,
  } as const;
  const assistant = /assistants?\b|assistent|asystent|asystenc|avustaj|asistentes? de IA/i;

  test("the sentence that says what an AI agent is is the owner's, and the rule that finds 'assistant' can fail", () => {
    expect(messages.en.apps.store.safeWhat).toBe(
      "An AI agent is an AI program that works in obop for a person, and can do no more than that person may.",
    );
    for (const example of [
      "AI assistants and this app",
      "KI-Assistenten und diese App",
      "Les assistants IA",
      "Asystenci AI i ta aplikacja",
      "Tekoälyavustajat näkevät",
      "Los asistentes de IA",
      "AI-assistenter och den här appen",
    ])
      expect(example).toMatch(assistant);
    expect("Nombre del asistente").not.toMatch(assistant);
  });

  // One test for each language (30 pages each), so that none runs past the 30 seconds a test has.
  for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
    test(`${locale}: every app page explains what an AI agent is once, right under the heading, in the language's own word, and says assistant nowhere`, async ({
      page,
      request,
    }) => {
      const s = messages[locale].apps.store;
      const urls = (await pagesOf(request, locale)).filter((u) => /\/apps\/.+\/$/.test(u));
      expect(urls, locale).toHaveLength(30);
      for (const url of urls) {
        const where = `${locale} ${url}`;
        await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
        await expect(page.locator("#safe-with-agents"), where).toHaveText(s.safe);
        expect(s.safe, where).toMatch(agent[locale]);
        await expect(
          page.locator("#safe-with-agents + .app-safe-what + .app-safe"),
          where,
        ).toHaveCount(1);
        await expect(page.locator(".app-safe-what"), where).toHaveText(s.safeWhat);
        // The plain part is the page without its folded technical part; the sentence is in it once,
        // and nowhere else on the page.
        const plain = await page.locator("main").evaluate((el) => {
          const copy = el.cloneNode(true) as HTMLElement;
          copy.querySelector("#developers")?.remove();
          return copy.textContent ?? "";
        });
        expect(plain.split(s.safeWhat).length - 1, `${where}: the sentence, once`).toBe(1);
        expect(plain, `${where}: no assistant`).not.toMatch(assistant);
        const all = await page.locator("main").evaluate((el) => el.textContent ?? "");
        expect(all.split(s.safeWhat).length - 1, `${where}: not in the technical part`).toBe(1);
      }
    });
  }

  test("the section after the technical part lists the other apps of the category, and says so", async ({
    page,
  }) => {
    // It used to be called "Related apps", which promises more than it holds: the apps of the same
    // category, nothing else.
    for (const [locale, slug] of [
      ["en", "manufacturing"],
      ["de", "fleet"],
      ["fi", "subscriptions"],
    ] as const) {
      const m = messages[locale].apps;
      await page.goto(`${base()}${locale === "en" ? "" : `/${locale}`}/apps/${slug}/`);
      const heading = page.locator("main > .wrap > section:last-child > h2");
      await expect(heading).toHaveText(m.h.related);
      expect(m.h.related, locale).not.toMatch(
        /related|verwandt|liittyv|relacionad|liée|powiąz|relaterad/i,
      );
      await expect(
        page.locator("main > .wrap > section:last-child .app-icons a").first(),
      ).toBeVisible();
    }
  });

  test("one or two cards use the width of the column; the others keep their columns", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto(`${base()}/apps/invoicing/`);
    const edge = await page.evaluate(() => {
      const list = document.querySelector("#can-do ~ .app-cards")!;
      const cards = [...list.querySelectorAll(".app-card")].map((c) => c.getBoundingClientRect());
      return { cards: cards.length, gap: list.getBoundingClientRect().right - cards.at(-1)!.right };
    });
    expect(edge.cards).toBe(2);
    expect(edge.gap).toBeLessThan(2);
    // CRM has four actions: all shown, no fold for a single card. Fleet has nine: five are shown
    // (its two marked cards, Retire and Suspend, and the first three others: a store page shows a few
    // cards, not the manual) and the other four are in a fold that counts them.
    await page.goto(`${base()}/apps/crm/`);
    await expect(page.locator("#can-do ~ .app-cards .app-card")).toHaveCount(4);
    await expect(page.locator("#can-do ~ .app-more")).toHaveCount(0);
    await page.goto(`${base()}/apps/fleet/`);
    await expect(page.locator("#can-do ~ .app-cards .app-card")).toHaveCount(5);
    await expect(page.locator("#can-do ~ .app-more > summary")).toHaveText(
      messages.en.apps.store.showMoreActions.replace("{n}", "4"),
    );
    await expect(page.locator("#can-do ~ .app-more .app-card")).toHaveCount(4);
  });

  test("a card that needs a person's approval is never behind a tap, on any app page", async ({
    page,
    request,
  }) => {
    // Two pages where the first three actions of the manifest carry no mark: Subscriptions (its three
    // marked cards are the fourth to the sixth) and eCommerce (its two refunds come late). The marked
    // cards are shown wherever they stand, and the first others in the manifest's order: three of them
    // beside fewer than three marked cards (eCommerce shows five of its eight), one beside three
    // (Subscriptions has six cards in all, none of them folded: one other card is shown beside three
    // marked ones, and the fold would have held one card more than it saves).
    for (const locale of ["en", "sv"] as const) {
      const s = messages[locale].apps.store;
      const at = (slug: string) => `${base()}${locale === "en" ? "" : `/${locale}`}/apps/${slug}/`;
      for (const [slug, marked, shown, folded] of [
        ["subscriptions", 3, 6, 0],
        ["ecommerce", 2, 5, 3],
      ] as const) {
        await page.goto(at(slug));
        const where = `${locale} ${slug}`;
        const top = page.locator("#can-do ~ .app-cards > .app-card");
        await expect(top, where).toHaveCount(shown);
        await expect(top.locator(".app-card-note"), where).toHaveCount(marked);
        for (const note of await top.locator(".app-card-note > span:last-child").all()) {
          await expect(note, where).toHaveText(s.needsApproval);
          await expect(note, `${where}: the words are drawn with the fold closed`).toBeVisible();
        }
        const fold = page.locator("#can-do ~ .app-more");
        await expect(fold, where).toHaveCount(folded === 0 ? 0 : 1);
        if (folded === 0) continue;
        await expect(fold, where).toHaveJSProperty("open", false);
        await expect(fold.locator("summary"), where).toHaveText(
          s.showMoreActions.replace("{n}", String(folded)),
        );
        await expect(fold.locator(".app-card"), where).toHaveCount(folded);
        await expect(fold.locator(".app-card-note"), where).toHaveCount(0);
      }
    }
    // Subscriptions opens with its lifecycle, in the manifest's order, and not with three
    // cancellations: its first step is the first card.
    await page.goto(`${base()}/apps/subscriptions/`);
    await expect(page.locator("#can-do ~ .app-cards > .app-card .app-card-title")).toHaveText([
      "Activate",
      "Mark past due",
      "Recover",
      "Cancel trial",
      "Cancel",
      "Cancel overdue",
    ]);
    // And on every app page: no fold holds a marked card, and there are marked cards to hold.
    let marked = 0;
    let folds = 0;
    for (const url of (await pagesOf(request, "en")).filter((u) => /\/apps\/.+\/$/.test(u))) {
      await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
      await expect(page.locator("main details .app-card-note"), url).toHaveCount(0);
      marked += await page.locator("main .app-card-note").count();
      folds += await page.locator("#can-do ~ .app-more").count();
    }
    expect(marked, "cards with the approval mark").toBeGreaterThan(30);
    expect(folds, "pages that fold some of their actions").toBeGreaterThan(5);
  });

  // The limit is set for the group (a limit set in a test's body does not cover its fixtures): the
  // test loads 77 pages, which is more than the repository's 30 s a test where a machine is slow.
  test.describe("the cards that keep", () => {
    test.describe.configure({ timeout: 120_000 });

    test("a card whose words are a caveat (`keep` in data/apps.ts) is never behind a tap, in any language", async ({
      page,
      request,
    }) => {
      // The cards that state what an AI agent may do without approval (Website's four), that a step
      // starts no billing (Subscriptions), notifies no one (HR, Timesheets, Planning, Appointments),
      // contacts no vendor (Purchase), does not stop a driver being assigned a vehicle (Fleet) or sends
      // no email (Email Marketing's Schedule and its Campaign card), or sends an event to the remote
      // address (Connectors' Test), what Expenses' and Timesheets' approval does not do, and the log
      // that keeps no content. Their text is English on every page (it is written for the card), so it
      // is found by its words in all seven languages.
      // 7 languages x 11 pages with 1 to 4 such cards each (77 loads, a page loaded once per language
      // and its cards read from it, not 17 loads per language); the limit is set for the group.
      //
      // The cards are the pinned list below, with their words read from `data/apps.ts` by key and not
      // by the `keep` flag: a card that loses its flag is still looked for on its page, and where that
      // leaves it in a fold the test fails on the page ("is behind a tap"), not on a count of the data.
      // (A card that is among the first three ordinary cards of its section stays open without the flag.
      // Fleet "Suspend" does: without `keep` it is still shown, as the third ordinary card, so the page
      // loop below cannot tell. What fails is the last assertion, the pinned list, and the test "one or
      // two cards use the width of the column; the others keep their columns", which counts the open
      // cards of the Fleet page: 5 expected, 4 found. A card that falls into a fold without its flag
      // fails on the page: Connectors' Transfer log is "behind a tap".) Seventeen cards have words of
      // their own and `keep`; the eighteenth, Expenses "Submit", keeps the manifest's translated words
      // (`keep` of the app) and is on a page that has no fold.
      const PINNED: [string, string][] = [
        ["connectors", "connection.test"],
        ["connectors", "data_flow_log"],
        ["fleet", "fleet_vehicle_driver.suspend"],
        ["purchase", "purchase_order.send"],
        ["hr", "hr_leave_request.request"],
        ["timesheets", "timesheets_entry.submit"],
        ["timesheets", "timesheets_entry.approve"],
        ["planning", "planning_shift.publish"],
        ["website", "website_page"],
        ["website", "website_menu_item"],
        ["website", "website_page_translation"],
        ["website", "website_blog_post_translation"],
        ["email_marketing", "email_marketing_campaign"],
        ["email_marketing", "email_marketing_campaign.schedule"],
        ["subscriptions", "subscriptions_subscription.activate"],
        ["appointments", "appointments_appointment.confirm"],
        ["expenses", "expenses_expense.approve"],
      ];
      const kept = PINNED.map(([id, key]) => {
        const text = APP_COPY.find((a) => a.id === id)?.cards?.[key]?.text;
        if (!text)
          throw new Error(`${id} ${key}: no such card with words of its own in data/apps.ts`);
        return { slug: id.replaceAll("_", "-"), text };
      });
      const bySlug = new Map<string, string[]>();
      for (const { slug, text } of kept) bySlug.set(slug, [...(bySlug.get(slug) ?? []), text]);
      for (const locale of Object.keys(messages)) {
        const prefix = locale === "en" ? "" : `/${locale}`;
        for (const [slug, texts] of bySlug) {
          await page.goto(`${base()}${prefix}/apps/${slug}/`);
          for (const text of texts) {
            const where = `${locale} ${slug}: "${text.slice(0, 40)}"`;
            const card = page.locator(".app-card-text", { hasText: text });
            await expect(card, where).toHaveCount(1);
            expect(
              await card.evaluate((el) => !!el.closest("details")),
              `${where} is behind a tap`,
            ).toBe(false);
            await expect(card, where).toBeVisible();
          }
        }
      }
      // What an AI agent may do without approval is not in any "Show N more" fold of the Website page,
      // in any language (the sentence is the same on all of them).
      for (const locale of Object.keys(messages)) {
        await page.goto(`${base()}${locale === "en" ? "" : `/${locale}`}/apps/website/`);
        const folds = await page.locator("main details.app-more").allTextContents();
        expect(folds.length, `${locale}: the Website page has folds to look in`).toBeGreaterThan(0);
        expect(
          folds.join(" "),
          `${locale}: no fold of the Website page says what an AI agent may do`,
        ).not.toMatch(/without approval|no further approval|AI agent/);
      }
      // The Markdown copy keeps all four in its list, as it keeps every card.
      const md = await (await request.get(`${base()}/apps/website.md`)).text();
      for (const { slug, text } of kept) if (slug === "website") expect(md).toContain(text);
      // The flags themselves, last (the page above is what a visitor sees): the cards that have `keep`
      // are the pinned ones, no more and no fewer.
      const flagged = APP_COPY.flatMap((app) =>
        Object.entries(app.cards ?? {})
          .filter(([, c]) => c.keep)
          .map(([key]) => key),
      );
      expect(flagged.sort(), "the cards that have keep, with words of their own").toEqual(
        PINNED.map(([, key]) => key).sort(),
      );
    });
  });

  test("the room rule holds on every drawn app page: the marked cards, and three others beside fewer than three of them, one beside three or more", async ({
    page,
    request,
  }) => {
    // Read from the drawn page, not from the rule's code: the open cards of "What you can do" and of
    // "What it keeps", the ones in the fold, and which of them are marked (the approval words, or a
    // `keep` card of data/apps.ts, found by its English words: a card that keeps the manifest's
    // translated words has none to find, and the one such card, Expenses "Submit", is on a page
    // without a fold). Where a fold exists, every marked card is open and the open cards that are not
    // marked are three while fewer than three cards are marked, and one from three marked cards on.
    await page.setViewportSize({ width: 390, height: 844 });
    // Measured at 390x844 on the head that last changed a card: Accounting, with seven open cards,
    // has it at 2.93 screens (2,476 px); the next are eCommerce (2.43, with five), Sign (2.29), Hr
    // (2.27), Fleet (2.19, with five), Subscriptions (2.18), Website (2.16) and Pos (2.14). Three
    // screens and a quarter is a ceiling, not a target: one more card on a page is caught by the
    // numbers in cards.test.ts.
    const LIMIT_SCREENS = 3.25;
    const keptTexts = APP_COPY.flatMap((app) =>
      Object.values(app.cards ?? {})
        .filter((c) => c.keep)
        .map((c) => c.text),
    );
    let sections = 0;
    let foldedSections = 0;
    let longest = 0;
    for (const url of (await pagesOf(request, "en")).filter((u) => /\/apps\/.+\/$/.test(u))) {
      await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
      const read = await page.evaluate((kept) => {
        const cards = (heading: string) => {
          const mark = (li: Element) =>
            !!li.querySelector(".app-card-note") ||
            kept.includes(li.querySelector(".app-card-text")?.textContent?.trim() ?? "");
          const open = [...document.querySelectorAll(`${heading} ~ .app-cards > .app-card`)];
          const folded = [...document.querySelectorAll(`${heading} ~ .app-more .app-card`)];
          return {
            open: open.length,
            folded: folded.length,
            openMarked: open.filter(mark).length,
            foldedMarked: folded.filter(mark).length,
          };
        };
        const get = document.querySelector("#get");
        return {
          can: cards("#can-do"),
          keeps: cards("#keeps"),
          getTop: get ? get.getBoundingClientRect().top + window.scrollY : null,
          heroPill: document.querySelector(".app-primary")!.getBoundingClientRect().bottom,
        };
      }, keptTexts);
      for (const [name, c] of [
        ["What you can do", read.can],
        ["What it keeps", read.keeps],
      ] as const) {
        const where = `${url} ${name}`;
        expect(c.foldedMarked, `${where}: a marked card in the fold`).toBe(0);
        sections++;
        if (c.folded === 0) continue;
        foldedSections++;
        expect(c.folded, `${where}: a fold of one card`).toBeGreaterThanOrEqual(2);
        expect(c.open - c.openMarked, `${where}: the other cards that are open`).toBe(
          c.openMarked >= 3 ? 1 : 3,
        );
      }
      // The first screen is the hero's: its button is on it, however many cards the page has.
      expect(read.heroPill, `${url}: the button is on the first screen`).toBeLessThanOrEqual(844);
      if (read.getTop !== null) longest = Math.max(longest, read.getTop);
    }
    expect(sections, "sections read").toBeGreaterThan(50);
    // Ten sections fold something under the room rule (eleven under the old cap, which left Email
    // Marketing's actions two cards to fold; three others beside two marked cards leave none).
    expect(foldedSections, "sections with a fold").toBeGreaterThanOrEqual(10);
    // The Get box, after the cards of "What you can do", is where a marketplace app's button jumps: on
    // a 390 px phone the longest page puts it within this many screens (Accounting: seven open cards).
    expect(longest, "the Get box, in pixels from the top of the longest page").toBeGreaterThan(0);
    expect(longest / 844, "the Get box is within this many screens").toBeLessThanOrEqual(
      LIMIT_SCREENS,
    );
  });

  test("the small word above a card's title is drawn on every card of a section or on none", async ({
    page,
  }) => {
    // The boxes of the small words of a section, the fold opened: [width, height] of each.
    const kickers = async (heading: string) => {
      await openFolds(page, false);
      return page.evaluate(
        (h) =>
          [
            ...document.querySelectorAll(
              `${h} ~ .app-cards .app-card-kicker, ${h} ~ .app-more .app-card-kicker`,
            ),
          ].map((k) => {
            const r = k.getBoundingClientRect();
            return [Math.round(r.width), Math.round(r.height)];
          }),
        heading,
      );
    };
    // CRM: four cards that all work on a lead. "LEAD" four times says nothing, so none is drawn;
    // each is still in its card's heading for a screen reader ("Lead Qualify").
    await page.goto(`${base()}/apps/crm/`);
    const crm = await kickers("#can-do");
    expect(crm, "CRM has four such words in the page").toHaveLength(4);
    for (const [w, h] of crm) expect(Math.max(w!, h!), "CRM: no small word has a box").toBe(1);
    await expect(page.locator("#can-do ~ .app-cards .app-card h3").first()).toHaveText(
      "Lead Qualify",
    );
    // Swedish Expenses: one thing with two words (the product's and the English one on a card that
    // is shown in English). A change of language is not a change of thing: none is drawn.
    await page.goto(`${base()}/sv/apps/expenses/`);
    const words = await page.locator("#can-do ~ .app-cards .app-card-kicker").allTextContents();
    expect(new Set(words).size, `the words are ${words.join(", ")}`).toBeGreaterThan(1);
    for (const [w, h] of await kickers("#can-do"))
      expect(Math.max(w!, h!), "sv Expenses: no small word has a box").toBe(1);
    // Accounting works on several things (fiscal years, periods, journal entries ...): every card
    // says its thing, the first card of the fold too, at 1440 px (three cards a row) and on a phone.
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      for (const path of ["/apps/accounting/", "/apps/ecommerce/", "/sv/apps/projects/"]) {
        await page.goto(`${base()}${path}`);
        const cards = await page.locator("#can-do ~ * .app-card, #can-do ~ .app-card").count();
        const boxes = await kickers("#can-do");
        const where = `${path} at ${width}px`;
        expect(boxes.length, `${where}: one small word a card`).toBe(cards);
        expect(cards, where).toBeGreaterThan(4);
        for (const [w, h] of boxes) {
          expect(w, `${where}: a small word is drawn`).toBeGreaterThan(20);
          expect(h, `${where}: a small word is drawn`).toBeGreaterThan(8);
        }
        // In a row of cards every title starts at one height (a card without its word started
        // higher than its neighbours).
        const ragged = await page.evaluate(() => {
          const rows = new Map<number, number[]>();
          for (const c of document.querySelectorAll(
            "#can-do ~ .app-cards .app-card, #can-do ~ .app-more .app-card",
          )) {
            const top = Math.round(c.getBoundingClientRect().top);
            const title = c.querySelector(".app-card-title")!.getBoundingClientRect().top;
            rows.set(top, [...(rows.get(top) ?? []), Math.round(title - top)]);
          }
          return [...rows.values()].filter((r) => new Set(r).size > 1);
        });
        expect(ragged, `${where}: rows whose titles start at different heights`).toEqual([]);
      }
    }
    // What it keeps: a card there is the thing itself and has no small word.
    await expect(
      page.locator("#keeps ~ * .app-card-kicker, #keeps ~ .app-card-kicker"),
    ).toHaveCount(0);
  });

  test("English words are not hyphenated; the languages with long compounds hyphenate their own", async ({
    page,
  }) => {
    const hyphens = (sel: string) =>
      page
        .locator(sel)
        .first()
        .evaluate((el) => getComputedStyle(el).hyphens);
    await page.goto(`${base()}/apps/ecommerce/`);
    for (const sel of [".app-card-text", ".app-card h3", ".app-facts dd", ".app-hero h1"])
      expect(await hyphens(sel), sel).toBe("manual");
    await page.goto(`${base()}/de/apps/ecommerce/`);
    for (const sel of [".app-card-text", ".app-card h3", ".app-hero h1", ".app-icons a span"])
      expect(await hyphens(sel), `de ${sel}`).toBe("auto");
    // A short value in the strip ("3 Apps", "AGPL-3.0-only") is never split, in any language.
    expect(await hyphens(".app-facts dd"), "de .app-facts dd").toBe("manual");
    await expect(page.locator(".app-purpose")).toHaveAttribute("lang", "en");
    expect(await hyphens(".app-purpose")).toBe("manual");
  });

  test("the app icons are sized by the page in rem, with squircle corners and no inline pixel size", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.goto(`${base()}/apps/`);
    const icons = await page.evaluate(() => {
      const size = (sel: string) => {
        const el = document.querySelector(sel) as HTMLElement;
        const r = el.getBoundingClientRect();
        return {
          w: r.width,
          inline: el.getAttribute("style") ?? "",
          radius: getComputedStyle(el).borderTopLeftRadius,
        };
      };
      return { tile: size(".store-tile .app-icon"), row: size(".store-row .app-icon") };
    });
    expect([icons.tile.w, icons.row.w]).toEqual([96, 48]);
    for (const i of [icons.tile, icons.row]) {
      expect(i.inline).not.toMatch(/(?:^|;)\s*(?:width|height)\s*:/);
      expect(i.radius).toBe("22.37%"); // the squircle
    }
    await page.goto(`${base()}/apps/invoicing/`);
    expect((await page.locator(".app-hero .app-icon").boundingBox())!.width).toBe(120);
    expect((await page.locator(".app-icons .app-icon").first().boundingBox())!.width).toBe(64);
  });

  test("search still finds the words only the technical part uses, and the facts of every app", async ({
    request,
  }) => {
    const index = (await (await request.get(`${base()}/search/en.json`)).json()) as [
      string,
      string,
      string,
      string,
    ][];
    const apps = index.filter(([url]) => /^\/apps\/[^/]+\/$/.test(url));
    expect(apps).toHaveLength(30);
    const having = (word: string) =>
      apps.filter(([, , text]) => text.toLowerCase().includes(word.toLowerCase())).length;
    // Keep licence and publisher details searchable for all apps.
    expect(having("website.user")).toBeGreaterThanOrEqual(1);
    expect(having("refunded")).toBeGreaterThanOrEqual(1);
    expect(having("gapless")).toBeGreaterThanOrEqual(3);
    expect(having("AGPL-3.0-only")).toBe(30);
    expect(having("SpaceCorps")).toBe(30);
  });

  test("docs: sidebar, breadcrumb, previous and next, edit link, table of contents", async ({
    page,
  }) => {
    await page.goto(`${base()}/docs/`);
    const side = page.locator(".docs-side").getByRole("navigation", { name: "Documentation" });
    await side.getByRole("link", { name: "Connect your CRM over MCP" }).click();
    await expect(page).toHaveURL(`${base()}/docs/agents/mcp/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Connect your CRM over MCP");
    await expect(page.getByRole("navigation", { name: "Breadcrumb" })).toContainText(
      "Documentation",
    );
    await expect(page.getByRole("link", { name: "Edit this page on GitHub" })).toHaveAttribute(
      "href",
      "https://github.com/SpaceCorps/obop/edit/main/src/web/apps/site/content/en/docs/agents/mcp.md",
    );
    await expect(page.locator("a[rel=prev]")).toContainText("Create an agent token");
    await expect(page.locator("a[rel=next]")).toContainText("Use the REST API");
    await expect(page.getByRole("navigation", { name: "On this page" })).toContainText(
      "MCP over stdio",
    );
    await expect(page.getByRole("heading", { name: "Cursor" }).first()).toBeVisible();
  });

  test("the module manifest reference is rendered from docs/MODULES.md", async ({ page }) => {
    await page.goto(`${base()}/docs/reference/module-manifest/`);
    await expect(page.getByRole("link", { name: "Edit this page on GitHub" })).toHaveAttribute(
      "href",
      "https://github.com/SpaceCorps/obop/edit/main/docs/MODULES.md",
    );
    await expect(
      page.getByRole("heading", { name: /How to write a module|What a module is/ }).first(),
    ).toBeVisible();
    await expect(page.getByText('class = "none"').first()).toBeVisible();
  });

  test("the marketplace lists the 23 bundled packages and how to publish", async ({ page }) => {
    await page.goto(`${base()}/marketplace/`);
    await expect(page.locator("table tbody tr")).toHaveCount(23);
    await expect(page.getByText("index.json").first()).toBeVisible();
  });

  test("changelog, roadmap, trust pages and the brand downloads exist", async ({
    page,
    request,
  }) => {
    for (const [path, h1] of [
      ["/changelog/", "Changelog"],
      ["/roadmap/", "Roadmap"],
      ["/about/", "About"],
      ["/contact/", "Contact"],
      ["/security/", "Security"],
      ["/privacy/", "Privacy"],
      ["/terms/", "Terms"],
      ["/brand/", "Brand"],
      ["/about/community/", "Community"],
      ["/about/status/", "Status"],
      ["/platform/", "Platform"],
      ["/pricing/", "Self-hosted CRM and invoicing without per-user fees"],
    ] as const) {
      await page.goto(`${base()}${path}`);
      await expect(page.getByRole("heading", { level: 1 }), path).toHaveText(h1);
    }
    await page.goto(`${base()}/privacy/`);
    await expect(page.getByText("This is a draft.")).toBeVisible();
    await page.goto(`${base()}/changelog/`);
    expect(await page.locator("h2").count()).toBeGreaterThan(0);
    for (const f of [
      "obop-logo.svg",
      "obop-logo-white.svg",
      "obop-mark.svg",
      "obop-wordmark.svg",
    ]) {
      const r = await request.get(`${base()}/brand/${f}`);
      expect(r.status(), f).toBe(200);
      expect(await r.text()).toContain("<svg");
    }
  });

  test("pricing comparison shows the planned server fees separately from one-time packs", async ({
    page,
  }) => {
    for (const [lang, m] of Object.entries(messages)) {
      await page.goto(base() + (lang === "en" ? "" : "/" + lang) + "/pricing/");
      await expect(page.locator(".pricing .pricing-status")).toContainText(m.pricing.plannedBadge);
      const prefix = lang === "en" ? "" : "/" + lang;
      await expect(
        page.locator(".own").getByRole("link", { name: m.discovery.question }),
      ).toHaveAttribute("href", `${prefix}/apps/crm/#lead-to-invoice`);
      await expect(page.locator(".servers tbody tr")).toHaveCount(5);
      await expect(page.locator(".servers .selected input:checked")).toHaveValue("private-15");
      await expect(page.locator(".packs .pack")).toHaveCount(6);
      await expect(page.locator(".estimate")).toContainText(m.pricing.plans[2]!.price);
      await expect(page.locator(".servers .server-choice strong")).toHaveText(
        servers(m).flatMap((s) => s.offers.map((o) => o.price)),
      );
      await expect(page.locator(".servers .server-choice .spec")).toHaveText(
        servers(m).flatMap((s) => s.offers.map((o) => `${o.vcpu} vCPU · ${o.ram} RAM`)),
      );
      await expect(page.locator(".on-prem")).toContainText(m.pricing.onPrem);
      await expect(page.locator(".on-prem a")).toHaveAttribute(
        "href",
        "https://calendar.app.google/CDzAfkLyurVYpe6R6",
      );
      await expect(page.locator(".pricing")).toContainText(m.pricing.note);
      // textContent joins adjacent table cells ("Par personne" + "Team" contains "sonnet").
      await expect(page.locator(".pricing")).not.toContainText(/sliplane|haiku|sonnet|US\$/i, {
        useInnerText: true,
      });
      await expect(page.locator(".pack").last()).toContainText("500 " + m.pricing.tokens);
      await expect(page.locator(".pack").last()).toContainText("$400");
      await expect(page.locator(".pack").last()).toContainText("−20%");
      await expect(page.locator(".custom")).toContainText(m.pricing.custom);
      await expect(page.locator(".own")).toContainText(m.pricing.plans[0]!.price);
      await expect(page.locator(".pricing section").first()).toContainText(m.pricing.ownAI);
      await expect(page.locator(".own")).toContainText("Anthropic Messages");
      await expect(page.locator(".own")).toContainText("OpenAI");
      await expect(page.locator(".packs")).not.toContainText("$0");
    }
  });

  test("blog archive pages work without scripts", async ({ page }) => {
    await page.goto(base() + "/blog/");
    await expect(page.locator(".articles article")).toHaveCount(7);
    await expect(page.locator(".articles img.preview[src]")).toHaveCount(7);
    const first = await page.locator(".articles h3").first().innerText();
    await page.locator(".archive [rel=next]").click();
    await expect(page.locator(".articles")).not.toContainText(first);
    await expect(page.locator(".archive [rel=prev]")).toHaveAttribute("href", "/blog/");
  });

  test("the page about the AI assistant and the start page show the back office in the language of the page", async ({
    page,
  }) => {
    for (const [locale, m] of Object.entries(messages)) {
      const prefix = locale === "en" ? "" : `/${locale}`;
      // Every picture is there, has the size the page keeps free for it, and says what it shows.
      const loaded = (sel: string) =>
        page.locator(sel).evaluateAll((all) =>
          Promise.all(
            (all as HTMLImageElement[]).map(async (i) => {
              i.loading = "eager";
              await i.decode();
              const twice =
                i.naturalWidth === 2 * i.width || i.width < Number(i.getAttribute("width"));
              return { src: new URL(i.src).pathname, twice, alt: i.alt.length > 80 };
            }),
          ),
        );
      const shot = (name: string) => ({
        src: `/pictures/assistant/${name}.${locale}.png`,
        twice: true,
        alt: true,
      });
      await page.goto(`${base()}${prefix}/assistant/`);
      await expect(page.getByRole("note")).toHaveCount(0);
      expect(await loaded("main img"), locale).toEqual(["chat", "levels", "approval"].map(shot));

      await page.goto(`${base()}${prefix}/`);
      const part = page.locator("section#assistant");
      await expect(part.getByRole("heading", { level: 2 })).toHaveText(m.home.assistantTitle);
      await expect(part.getByRole("link", { name: m.home.assistantCta })).toHaveAttribute(
        "href",
        `${prefix}/assistant/`,
      );
      expect(await loaded("section#assistant img"), locale).toEqual([shot("chat")]);
    }
  });

  test("the header has room for its links and buttons in every language, at every width that shows them", async ({
    page,
  }) => {
    for (const [locale, m] of Object.entries(messages))
      for (const width of [961, 1025, 1152, 1216, 1280, 1408, 1440]) {
        await page.setViewportSize({ width, height: 700 });
        await page.goto(`${base()}${locale === "en" ? "" : `/${locale}`}/about/`);
        await page.evaluate(() => document.fonts.ready);
        const links = page.locator("nav.main-nav > a:visible");
        await expect(links).toHaveText(m.nav.map((n) => n.label));
        await expect(page.locator("nav.main-nav .industry-menu summary")).toBeVisible();
        const room = await page.evaluate(() => {
          const shown = [...document.querySelectorAll("header .bar > *, header .bar a")]
            .map((e) => e.getBoundingClientRect())
            .filter((r) => r.width > 0);
          return {
            right: Math.max(...shown.map((r) => r.right)) <= document.documentElement.clientWidth,
            scroll: document.documentElement.scrollWidth <= document.documentElement.clientWidth,
          };
        });
        expect(room, `${locale} at ${width}`).toEqual({ right: true, scroll: true });
      }
  });

  test("the 404 page is friendly, has search and links, and asks not to be indexed", async ({
    page,
  }) => {
    await page.goto(`${base()}/404.html`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Page not found");
    await expect(page.getByRole("search")).toHaveCount(2); // header and page
    await expect(page.getByRole("link", { name: "Getting started" }).first()).toBeVisible();
    const list = page.locator(".notfound .linklist");
    await expect(list.getByRole("link", { name: "Community" })).toHaveAttribute(
      "href",
      "/about/community/",
    );
    await expect(list.getByRole("link", { name: "Status" })).toHaveAttribute(
      "href",
      "/about/status/",
    );
    await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", "noindex");
  });

  test("a translated German page shows German text, lang, hreflang and no banner", async ({
    page,
  }) => {
    const de = messages.de;
    await page.goto(`${base()}/de/`);
    await expect(page.locator("html")).toHaveAttribute("lang", "de");
    await expect(page.getByRole("heading", { level: 1 })).toContainText(de.home.titleA);
    await expect(page.locator('link[rel="alternate"][hreflang="en"]').first()).toHaveAttribute(
      "href",
      /\/$/,
    );
    await expect(page.locator('link[rel="alternate"][hreflang="de"]')).toHaveAttribute(
      "href",
      /\/de\/$/,
    );
    await expect(page.locator('link[rel="alternate"][hreflang="x-default"]')).toHaveAttribute(
      "href",
      new RegExp(`${base().replace(/\./g, "\\.")}|https?://`),
    );
    await expect(page.locator("#apps .app")).toHaveCount(30);
  });

  test("an untranslated page falls back to English with a visible notice and no alternates", async ({
    page,
  }) => {
    await page.goto(`${base()}/de/docs/reference/faq/`);
    await expect(page.locator("html")).toHaveAttribute("lang", "de");
    await expect(page.getByRole("note")).toContainText(messages.de.ui.notTranslatedTitle);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("FAQ");
    await expect(page.locator('link[rel="alternate"][hreflang]')).toHaveCount(0);
    await expect(page.locator('link[rel="canonical"]')).toHaveAttribute(
      "href",
      /\/docs\/reference\/faq\/$/,
    );
  });
});

test.describe("website behaviour with JavaScript", () => {
  test("the packing photo has enough pixels for a high-density desktop", async ({ page }) => {
    await page.setViewportSize({ width: 1920, height: 1080 });
    await page.goto(base() + "/");
    const photo = page.locator(".packing img");
    await photo.scrollIntoViewIfNeeded();
    const scale = await photo.evaluate(async (img: HTMLImageElement) => {
      await img.decode();
      return Math.min(img.naturalWidth / img.clientWidth, img.naturalHeight / img.clientHeight);
    });
    expect(scale).toBeGreaterThanOrEqual(2);
  });

  test("docs keep the selected article in place in the sidebar", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.goto(base() + "/docs/");
    const side = page.locator(".docs-side");
    const link = side.locator("a").last();
    await link.scrollIntoViewIfNeeded();
    const before = await side.evaluate((el) => el.scrollTop);
    expect(before).toBeGreaterThan(0);
    await link.click();
    await expect(link).toHaveAttribute("aria-current", "page");
    await expect.poll(() => side.evaluate((el) => el.scrollTop)).toBeCloseTo(before, 0);
    expect(await page.evaluate(() => window.scrollY)).toBe(0);
  });

  test("docs copy the Markdown mirror and offer a link if copying fails", async ({
    page,
    request,
  }) => {
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "clipboard", {
        value: {
          writeText: async (value: string) => {
            if (sessionStorage.getItem("copied")) throw new Error("Denied");
            sessionStorage.setItem("copied", value);
          },
        },
      });
    });
    await page.goto(base() + "/docs/agents/mcp/");
    const button = page.getByRole("button", { name: "Copy as Markdown" });
    await button.click();
    await expect(page.locator(".doc-markdown button")).toHaveText("Copied");
    const md = await (await request.get(base() + "/docs/agents/mcp.md")).text();
    expect(await page.evaluate(() => sessionStorage.getItem("copied"))).toBe(md);
    await page.reload();
    await button.click();
    await expect(page.locator(".doc-markdown a")).toBeVisible();
    await expect(page.locator(".doc-markdown a")).toHaveAttribute("href", "/docs/agents/mcp.md");
  });

  test("on-premises calls link directly to the SpaceCorps calendar", async ({ page }) => {
    const schedule = "https://calendar.app.google/CDzAfkLyurVYpe6R6";
    for (const path of ["/", "/pricing/", "/contact/"]) {
      await page.goto(base() + path);
      const link = page.locator("main .booking a");
      await expect(link).toHaveAccessibleName(messages.en.pricing.onPremCta);
      await expect(link).toHaveAttribute("href", schedule);
      await expect(link).toHaveAttribute("rel", "noreferrer");
      await expect(page.locator("main .booking")).toContainText("Google Calendar");
      await expect(page.locator('a[href*="issues/new?title=Commercial"]')).toHaveCount(0);
    }
    await expect(page.locator("#on-premises")).toBeVisible();
    await expect(
      page.getByRole("link", { name: "Schedule a call with SpaceCorps" }),
    ).toHaveAttribute("href", schedule);
  });

  test("pricing uses the chosen team size and a separate shared AI budget", async ({ page }) => {
    await page.goto(base() + "/pricing/");
    await expect(page.locator('.calculator input[type="number"]')).toHaveCount(0);
    const rows = page.locator(".servers tbody tr");
    const price = page.locator(".amount");
    const total = page.locator(".total strong");
    const packs = page.locator(".pack input");
    await expect(price).toHaveText("€79");
    await expect(total).toHaveText("≈ 15");
    await expect(page.locator(".balance")).toHaveText(messages.en.pricing.enough);
    for (const [i, server] of servers(messages.en).entries()) {
      for (const [j, offer] of server.offers.entries()) {
        await rows.nth(i).locator(".server-choice").nth(j).click();
        await expect(price).toHaveText(offer.price);
        await expect(page.locator(".vm-type")).toHaveText(offer.label);
        await expect(page.locator(".plan-name")).toHaveText(server.name);
        await expect(page.locator(".average")).toHaveText(offer.perPerson);
        await expect(page.locator(".base-tokens")).toHaveText(String(server.credits));
      }
    }
    await rows.nth(2).locator("input").first().check();
    await expect(price).toHaveText("€199");
    await page.locator(".servers input:checked").press("ArrowDown");
    await expect(price).toHaveText("€599");
    await page.getByLabel("AI use per person").selectOption("5");
    await expect(total).toHaveText("≈ 18");
    await expect(page.locator(".pack-coverage").last()).toContainText("≈ 100");
    await packs.first().check();
    await packs.last().check();
    await expect(price).toHaveText("€599");
    await expect(page.locator(".pack-price strong")).toHaveText("$410");
    await expect(page.locator(".addon-cost strong")).toHaveText("+510");
    await expect(total).toHaveText("≈ 120");
    await packs.last().press("Space");
    await packs.first().uncheck();
    await expect(page.locator(".pack-price")).toBeHidden();
    await expect(page.locator(".addon-cost")).toBeHidden();
    await expect(page.locator(".average")).toHaveText("€11.98");
    await expect(page.locator(".custom")).toBeVisible();
  });
  test("blog archive search includes older posts and clears back to the page", async ({ page }) => {
    await page.goto(base() + "/blog/");
    const box = page.locator(".archive input");
    await box.fill("e-invoicing");
    await expect(
      page.locator('.articles a[href="/blog/e-invoicing-for-germany-and-sweden/"]'),
    ).toBeVisible();
    await expect(
      page.locator('.articles a[href="/blog/e-invoicing-for-germany-and-sweden/"] img'),
    ).toHaveAttribute("src", "/pictures/apps/invoicing.png");
    await box.fill("zznomatches999");
    await expect(page.locator(".archive [role=status]")).toBeVisible();
    await box.clear();
    await expect(page.locator(".articles article")).toHaveCount(7);
  });
  test("search finds a docs page and opens it; the search page works", async ({ page }) => {
    await page.goto(`${base()}/docs/`);
    await page.getByRole("searchbox", { name: "Search" }).first().fill("agent token");
    const hit = page.locator(".search-results a", { hasText: "Create an agent token" }).first();
    await expect(hit).toBeVisible();
    await hit.click();
    await expect(page).toHaveURL(/\/docs\/agents\/tokens\/$/);

    await page.goto(`${base()}/search/?q=masking`);
    await expect(page.locator(".search-list a").first()).toBeVisible();
    await expect(page.locator(".search-list")).toContainText("Masking tokens");
  });

  test("the language switcher lists the seven languages and reaches the German page", async ({
    page,
  }) => {
    await page.goto(`${base()}/docs/agents/mcp/`);
    await page.locator("details.lang summary").click();
    await expect(page.locator("details.lang a")).toHaveCount(7);
    await page.locator("details.lang a", { hasText: "Deutsch" }).click();
    await expect(page).toHaveURL(`${base()}/de/docs/agents/mcp/`);
    await expect(page.locator("html")).toHaveAttribute("lang", "de");
    await expect(page.getByRole("heading", { level: 1 })).not.toHaveText(
      "Connect your CRM over MCP",
    );
  });

  test("an untranslated page is linked at its English address only", async ({ page, request }) => {
    for (const path of ["/de/", "/de/docs/agents/", "/sv/apps/crm/", "/de/docs/reference/faq/"]) {
      await page.goto(`${base()}${path}`);
      const hrefs = await page
        .locator("a[href^='/']")
        .evaluateAll((as) => as.map((a) => a.getAttribute("href")!));
      expect(hrefs, path).not.toContain("/de/docs/reference/faq/");
      expect(
        hrefs.filter((h) => /^\/(de|sv)\/(brand|marketplace|docs\/reference)\b/.test(h)),
        path,
      ).toEqual([]);
    }
    await expect(page.locator(".doc-markdown a")).toHaveAttribute("href", "/docs/reference/faq.md");
    // A translated page keeps the language.
    await page.goto(`${base()}/de/docs/agents/`);
    await expect(page.locator(".doc-markdown a")).toHaveAttribute("href", "/de/docs/agents.md");
    await expect(page.locator('a[href="/de/docs/agents/mcp/"]').first()).toBeAttached();
    const search = await (await request.get(`${base()}/search/`)).text();
    expect(search).toContain('<meta name="robots" content="noindex">');
    const sitemap = await (await request.get(`${base()}/sitemap-en.xml`)).text();
    expect(sitemap).not.toContain("/search/");
  });

  test("the theme toggle switches and is remembered", async ({ page }) => {
    await page.goto(`${base()}/`);
    const toggle = page.getByRole("button", { name: "Switch between light and dark" });
    await expect(toggle).toBeVisible();
    const expectCenteredIcon = async () => {
      const button = (await toggle.boundingBox())!;
      const icon = (await toggle.locator("svg:visible").boundingBox())!;
      const offset = icon.y + icon.height / 2 - (button.y + button.height / 2);
      expect(Math.abs(offset)).toBeLessThan(1);
    };
    await expectCenteredIcon();
    await toggle.click();
    await expectCenteredIcon();
    const first = await page.locator("html").getAttribute("data-theme");
    expect(["light", "dark"]).toContain(first);
    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("data-theme", first!);
  });

  test("code blocks have a copy button", async ({ page, context }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.goto(`${base()}/docs/getting-started/`);
    const block = page.locator('div[class*="language-"]').first();
    await block.hover();
    await block.getByRole("button", { name: "Copy" }).click();
    await expect(block.getByRole("button", { name: "Copied" })).toBeVisible();
  });

  test("the install box of a marketplace app has the copy button", async ({ page, context }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.goto(`${base()}/apps/helpdesk/`);
    const block = page.locator('.app-getbox div[class*="language-"]');
    await block.hover();
    await block.getByRole("button", { name: "Copy" }).click();
    await expect(block.getByRole("button", { name: "Copied" })).toBeVisible();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      "obop modules install-from helpdesk",
    );
  });

  test("a link to a heading inside the folded developer part opens it", async ({ page }) => {
    await page.goto(`${base()}/apps/invoicing/#models`);
    await expect(page.locator("details#developers")).toHaveJSProperty("open", true);
    await expect(page.locator("#models")).toBeInViewport();
    // The ring that the link puts on the heading hugs its text: the heading has no padding of its
    // own (the rule above it is drawn outside its box), so the ring is one line high, not 60 px.
    await expect(page.locator("#models")).toBeFocused();
    // The rule above the heading is drawn: a declared border style is not enough (a rule with no box,
    // no content or no width has one and draws nothing), so the rule's own box is read (the used
    // size of the ::before) and so is the air above the heading that it sits in.
    const ring = await page.locator("#models").evaluate((el) => {
      const before = getComputedStyle(el, "::before");
      const heading = el.getBoundingClientRect();
      const above = el.previousElementSibling!.getBoundingClientRect();
      return {
        height: heading.height,
        line: parseFloat(getComputedStyle(el).lineHeight),
        padding: getComputedStyle(el).paddingBlockStart,
        rule: {
          style: before.borderBlockStartStyle,
          border: parseFloat(before.borderBlockStartWidth),
          display: before.display,
          content: before.content,
          width: parseFloat(before.width),
          offset: parseFloat(before.top),
        },
        gap: heading.top - above.bottom,
        wide: heading.width,
      };
    });
    expect(ring.padding).toBe("0px");
    expect(ring.height).toBeLessThan(ring.line * 1.5);
    expect(ring.rule.style, "the rule above the heading is solid").toBe("solid");
    expect(ring.rule.border, "the rule above the heading has a line").toBeGreaterThanOrEqual(1);
    expect(ring.rule.display, "the rule above the heading is shown").not.toBe("none");
    expect(ring.rule.content, "the rule above the heading has a box").toBe('""');
    expect(ring.rule.width, "the rule above the heading is as wide as the heading").toBeGreaterThan(
      ring.wide - 1,
    );
    expect(ring.rule.offset, "the rule is drawn above the heading, not on it").toBeLessThan(-10);
    // The rule sits in the air between this heading and what is above it, which is a section break.
    expect(ring.gap, "air above the heading").toBeGreaterThanOrEqual(48);
    expect(-ring.rule.offset, "the rule is inside that air").toBeLessThan(ring.gap);
    await page.goto(`${base()}/apps/invoicing/`);
    await expect(page.locator("details#developers")).toHaveJSProperty("open", false);
  });

  test("site.js alone opens the folded part for a link to a heading in it", async ({ page }) => {
    // Chrome opens a closed <details> for a fragment link by itself, so this test closes it again
    // and sends a synthetic hashchange, which no browser answers natively: only the script does.
    // The page scrolls smoothly (style.css), and a smooth scroll that is still running would race
    // with the test's own: so smooth scrolling is off for the test (reduced motion turns it off), and
    // the first jump to #models has finished before the fold is closed.
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto(`${base()}/apps/invoicing/#models`);
    await expect(page.locator("#models")).toBeInViewport();
    const dev = page.locator("details#developers");
    await page.evaluate(() => {
      (document.querySelector("details#developers") as HTMLDetailsElement).open = false;
      window.scrollTo({ top: 0, behavior: "instant" });
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await expect(dev).toHaveJSProperty("open", true);
    await expect(page.locator("#models")).toBeInViewport();
  });

  test("the copy button shows only once site.js has wired it, and has a name in the markup", async ({
    page,
    request,
  }) => {
    const html = await (await request.get(`${base()}/apps/helpdesk/`)).text();
    expect(html).toMatch(/<button class="copy" type="button" aria-label="Copy">/);
    // On every apps page, in every language, each copy button is named in the markup itself (the
    // script that shows it must not be what gives it a name): the install box says "Copy" in the
    // page language, the code blocks of the technical part carry a title.
    for (const locale of Object.keys(messages) as (keyof typeof messages)[])
      for (const url of (await pagesOf(request, locale)).filter((u) => /\/apps\/.+\/$/.test(u))) {
        const page_ = await (await request.get(`${base()}${url}`)).text();
        for (const tag of page_.match(/<button[^>]*\bclass="copy"[^>]*>/g) ?? [])
          expect(tag, `${locale} ${url}`).toMatch(/aria-label="[^"]+"|title="[^"]+"/);
        const box = page_.includes('class="app-getbox"');
        if (box)
          expect(page_, `${locale} ${url}`).toContain(
            `<button class="copy" type="button" aria-label="${messages[locale].ui.copy}">`,
          );
      }
    // A script that is served but wires nothing (an aborted request would also log a console error).
    await page.route("**/site/site.js", (route) =>
      route.fulfill({ contentType: "text/javascript", body: "" }),
    );
    await page.goto(`${base()}/apps/helpdesk/`);
    await expect(page.locator(".app-getbox button.copy")).toBeHidden();
  });

  test("a link to a row's heading opens the row with the script; without the script it lands on the closed row", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    const row = (id: string) => page.locator("details.app-row", { has: page.locator(`#${id}`) });
    // With the script: on arrival, and for a link followed later on the same page.
    for (const id of ["information", "for-developers"]) {
      await page.goto(`${base()}/apps/invoicing/#${id}`);
      await expect(row(id), `#${id} on arrival`).toHaveJSProperty("open", true);
      await expect(page.locator(`#${id}`)).toBeInViewport();
    }
    await page.goto(`${base()}/apps/invoicing/`);
    for (const id of ["information", "for-developers"])
      await expect(row(id), `#${id} without a link`).toHaveJSProperty("open", false);
    await page.evaluate(() => {
      location.hash = "#information";
    });
    await expect(row("information"), "a link followed on the page").toHaveJSProperty("open", true);
    await expect(row("for-developers")).toHaveJSProperty("open", false);
    // Without the script (served, but wiring nothing): the heading of a row is in its <summary>,
    // which is outside what a browser reveals for a fragment, so the row stays closed. The link
    // still lands on the row, which is one tap from open. An id inside a row is revealed by the
    // browser itself.
    await page.route("**/site/site.js", (route) =>
      route.fulfill({ contentType: "text/javascript", body: "" }),
    );
    // Another app's page, so that the page is loaded anew (the address above, fragment and all, is
    // the one this page already has: going to it again would not load it, and the row would still be
    // open from the step before).
    await page.goto(`${base()}/apps/helpdesk/#information`);
    await expect(page.locator("#information")).toBeInViewport();
    await expect(row("information"), "no script: the row is closed").toHaveJSProperty(
      "open",
      false,
    );
    await expect(page.locator("html.js-ready"), "the script wired nothing").toHaveCount(0);
    await page.goto(`${base()}/apps/crm/#models`);
    await expect(page.locator("details#developers")).toHaveJSProperty("open", true);
    await expect(page.locator("#models")).toBeInViewport();
  });
});

test.describe("language hint", () => {
  test.use({ locale: "de-DE" });

  test("a German browser sees a dismissible hint on / and is never redirected", async ({
    page,
  }) => {
    await page.goto(`${base()}/`);
    const banner = page.getByRole("region", { name: "Language" });
    await expect(banner).toBeVisible();
    await expect(page).toHaveURL(`${base()}/`);
    await expect(banner.getByRole("link")).toHaveAttribute("href", "/de/");
    await banner.getByRole("button").click();
    await expect(banner).toBeHidden();
    await page.reload();
    await expect(banner).toBeHidden();
  });
});

test.describe("language hint for English browsers", () => {
  test.use({ locale: "en-GB" });
  test("no hint when the browser language is the page language", async ({ page }) => {
    await page.goto(`${base()}/`);
    await expect(page.getByRole("region", { name: "Language" })).toBeHidden();
  });
});

test.describe("crawlers and agents", () => {
  test("sitemap index, per-language sitemaps and robots.txt", async ({ request }) => {
    const index = await (await request.get(`${base()}/sitemap.xml`)).text();
    expect(index).toContain("<sitemapindex");
    for (const l of ["en", "de", "fr", "pl", "fi", "sv", "es"])
      expect(index).toContain(`/sitemap-${l}.xml`);
    expect(index).toContain("/community/sitemap.xml");

    const en = await (await request.get(`${base()}/sitemap-en.xml`)).text();
    expect(en).toContain("xmlns:xhtml");
    expect(en.match(/<url>/g)!.length).toBeGreaterThan(60);
    expect(en).toMatch(/hreflang="x-default"/);

    const robots = await (await request.get(`${base()}/robots.txt`)).text();
    expect(robots).toContain("Sitemap:");
    for (const agent of ["GPTBot", "ClaudeBot", "PerplexityBot", "Google-Extended"])
      expect(robots).toContain(`User-agent: ${agent}`);
    expect(robots).not.toMatch(/^Disallow:\s*\S/m);
  });

  test("llms.txt follows llmstxt.org and links to Markdown that exists", async ({ request }) => {
    const txt = await (await request.get(`${base()}/llms.txt`)).text();
    expect(txt.startsWith("# obop\n")).toBe(true);
    expect(txt).toMatch(/^> .+/m);
    // Only the site's own pages: external links (GitHub) are not served here.
    const links = [...txt.matchAll(/^- \[[^\]]+\]\((https?:\/\/[^)]+)\): .+$/gm)]
      .map((m) => new URL(m[1]!))
      .filter((u) => u.host !== "github.com")
      .map((u) => u.pathname);
    expect(links.length).toBeGreaterThan(40);
    for (const p of links.filter((_, i) => i % 6 === 0)) {
      const r = await request.get(`${base()}${p}`);
      expect(r.status(), p).toBe(200);
    }
    const full = await (await request.get(`${base()}/llms-full.txt`)).text();
    expect(full).toContain("Connect your CRM over MCP");
    expect(full.length).toBeGreaterThan(100_000);
  });

  test("every page has a Markdown mirror with front matter", async ({ request }) => {
    const md = await (await request.get(`${base()}/docs/agents/mcp.md`)).text();
    expect(md).toMatch(
      /^---\ntitle: "Connect your CRM over MCP"\ndescription: ".+"\ncanonical: "https?:\/\/.+\/docs\/agents\/mcp\/"/,
    );
    expect(md).toContain("# Connect your CRM over MCP");
    expect((await request.get(`${base()}/index.md`)).status()).toBe(200);
    expect((await request.get(`${base()}/de/index.md`)).status()).toBe(200);
    expect((await request.get(`${base()}/apps/crm.md`)).status()).toBe(200);
  });

  test("the Markdown copies of the apps index and of an app page match what the pages show", async ({
    request,
  }) => {
    const s = messages.en.apps.store;
    const index = await (await request.get(`${base()}/apps.md`)).text();
    expect(index).toContain(messages.en.apps.lead);
    expect(index).toContain(`## ${s.ready}`);
    expect(index).toContain(`## ${s.more}`);
    expect(index.match(/^- \[/gm)).toHaveLength(30);
    expect(index).not.toContain(`(${messages.en.apps.status.marketplace})`); // no status labels

    const app = await (await request.get(`${base()}/apps/helpdesk.md`)).text();
    for (const h of [s.canDo, s.keeps, s.safe, s.info, s.get, s.developers])
      expect(app, h).toContain(`## ${h}`);
    expect(app).toContain("- **Ticket: close** (" + s.needsApproval + ")");
    expect(app).toContain(s.getLead);
    expect(app).toContain(`[${s.openObop}](/docs/getting-started/)`);
    // The copy of a translated page leads to that language's Getting started, as its page does.
    const appDe = await (await request.get(`${base()}/de/apps/helpdesk.md`)).text();
    expect(appDe).toContain(`](/de/docs/getting-started/)`);
    expect(appDe).not.toContain("](/app/)");
    expect(app).toContain(s.getNote);
    expect(app).toContain("obop modules install-from helpdesk");
    // A built-in app has no Get section, only the line that says it is included.
    const builtin = await (await request.get(`${base()}/apps/invoicing.md`)).text();
    expect(builtin).not.toContain(`## ${s.get}`);
    expect(builtin).toContain(s.included);
    // On a translated page the copy says that the purpose is English, as the page does.
    const sv = await (await request.get(`${base()}/sv/apps/invoicing.md`)).text();
    expect(sv).toContain(messages.sv.apps.store.purposeEnglish);
    expect(sv).toContain("Fakturering");
    expect(app).toContain("### Models");
    expect(app).toContain(`- **${messages.en.apps.meta.version}:** 0.5.5`);
    // The page breaks a table token after an underscore or a dot with <wbr>; the copy, and
    // llms-full.txt which agents read, keep the plain token in backticks and no HTML tag.
    expect(app).toContain("`requester_email`");
    expect(app).not.toMatch(/<wbr>|<code>/);
    for (const url of ["/apps/crm.md", "/apps/accounting.md", "/de/apps/hr.md", "/llms-full.txt"]) {
      const text = await (await request.get(`${base()}${url}`)).text();
      expect(text, `${url}: no <wbr> in the Markdown`).not.toContain("<wbr>");
    }
    const crm = await (await request.get(`${base()}/apps/crm.md`)).text();
    expect(crm).toContain("`contact_email`");
    expect(crm).toContain("`crm.user`");
  });

  test("the wordings on the list of false sentences are on no deployed apps page, Markdown copy or llms-full.txt", async ({
    request,
  }) => {
    // The pages as built, not as the unit tests build them from the data: the words of each sentence in
    // apps/site/scripts/lib/claims.ts were once on a page and the module does not stand behind them.
    // (The product's own translations of the module are not looked at: they say the old words, which is
    // why a card that corrects one is English.)
    const urls = (await pagesOf(request, "en")).filter((u) => /^\/apps\/.+\/$/.test(u));
    expect(urls).toHaveLength(30);
    // The list is pinned, and every row can fail: it catches the sentence it was written for and
    // leaves alone the true sentences that stand where it was (claims.ts).
    expect(CLAIMS).toHaveLength(57);
    for (const { re, example, fine, why } of CLAIMS) {
      expect(example, `${re}: ${why}`).toMatch(re);
      for (const ok of fine ?? []) expect(ok, `${re} must leave this alone`).not.toMatch(re);
    }
    const texts = (await Promise.all(
      urls.map(async (u) => [
        u,
        await (await request.get(`${base()}${u.replace(/\/$/, "")}.md`)).text(),
      ]),
    )) as [string, string][];
    // The index holds the lead of the index, and llms.txt, which agents read first, repeats it (its
    // other sentences, about agents and approval, are the site's own and are not what the list is for).
    texts.push(["/apps.md", await (await request.get(`${base()}/apps.md`)).text()]);
    const all28 = CLAIMS.find((c) => c.re.source.includes("All 28"));
    if (!all28) throw new Error("the row for 'All 28 obop apps' is missing from claims.ts");
    expect(await (await request.get(`${base()}/llms.txt`)).text(), "llms.txt").not.toMatch(
      all28.re,
    );
    // llms-full.txt, which agents read, holds every page of the site: the app pages are its sections
    // that have "What it is for" (the changelog and the docs may use the same words for other things).
    const full = (await (await request.get(`${base()}/llms-full.txt`)).text())
      .split("\n\n---\n\n")
      .filter((section) => section.includes("\n## What it is for\n"));
    expect(full.length, "app sections in llms-full.txt").toBeGreaterThanOrEqual(30);
    full.forEach((section, i) => texts.push([`/llms-full.txt (app section ${i + 1})`, section]));
    for (const [url, text] of texts)
      for (const { re, why } of CLAIMS) expect(text, `${url} ${re}: ${why}`).not.toMatch(re);
    // And the HTML of the pages that carried the worst of them says what is true.
    const html = await (await request.get(`${base()}/apps/accounting/`)).text();
    expect(html).toContain(
      "Entries dated in a closed period can no longer be created or changed until it is reopened.",
    );
    expect(await (await request.get(`${base()}/apps/purchase/`)).text()).toContain(
      "By itself, this does not contact the vendor.",
    );
  });

  test("the line about what an AI agent never sees names only what the app withholds, and the log is not said to be append-only", async ({
    request,
  }) => {
    // Money is in clear on these four pages (a vehicle's cost, an order total, a sale's amounts: their
    // data class is none), so none of them may say that money, bank details or pay are hidden.
    const line = async (slug: string) => {
      const md = await (await request.get(`${base()}/apps/${slug}.md`)).text();
      return /^- (AI agents never see the fields marked as sensitive\..*)$/m.exec(md)?.[1] ?? "";
    };
    const never = "AI agents never see the fields marked as sensitive. In this app:";
    const tail = " A price or a total is shown unless its field is one of these.";
    expect(await line("fleet")).toBe(`${never} confidential HR details.${tail}`);
    expect(await line("purchase")).toBe(`${never} sensitive financial details.${tail}`);
    expect(await line("pos")).toContain("sensitive financial details");
    expect(await line("ecommerce")).toBe(
      `${never} sensitive financial details and secrets (such as sign-in details).${tail}`,
    );
    for (const slug of ["fleet", "purchase", "pos", "ecommerce"]) {
      expect(await line(slug), slug).not.toMatch(/money|amount|bank|\bpay\b/i);
      expect(await line(slug), `${slug}: an amount is in clear`).toMatch(
        / A price or a total is shown unless its field is one of these\.$/,
      );
    }
    // Where no amount is in clear for an AI agent the sentence is not there (it was the tail of every
    // such line): Accounting, Expenses, Timesheets, Contacts, HR and Connectors.
    for (const slug of ["accounting", "expenses", "timesheets", "contacts", "hr", "connectors"]) {
      const text = await line(slug);
      expect(text, `${slug}: the line is there`).toContain(never);
      expect(text, `${slug}: no price or total is in clear`).not.toContain("A price or a total");
    }
    // An app that withholds nothing says nothing of the kind.
    expect(await line("crm")).toBe("");
    // The transfer log is deleted by the purge, and the technical part lists no delete for a model
    // that has none.
    const connectors = await (await request.get(`${base()}/apps/connectors.md`)).text();
    expect(connectors).toContain("not edited by people");
    expect(connectors).toContain("`connection.delete`");
    for (const model of ["data_flow_log", "sync_run", "consent", "egress_policy"])
      expect(connectors, model).not.toContain(`\`${model}.delete\``);
    // The contact's erase says what else it reaches.
    expect(await (await request.get(`${base()}/apps/contacts.md`)).text()).toContain(
      "The Connectors app also deletes the code names and links it kept for this contact.",
    );
    // A planning manager records the confirmation: the employee does not.
    expect(await (await request.get(`${base()}/apps/planning.md`)).text()).toContain(
      "Only a planning manager can do this.",
    );
  });

  // The caveats that only a developer needs are under "For developers" (data/apps.ts `limit` and
  // `limits`), in the page and in the Markdown copy, and not in the plain text above it. The sentences
  // are written out here, not read from the site's data, so a change of the data is a change here.
  test("the caveats that only a developer needs are in the folded part, and in English on a translated page", async ({
    request,
  }) => {
    const folded = [
      {
        slug: "ecommerce",
        text: "The refund through Stripe is tested only against a local stand-in, not against Stripe itself.",
      },
      { slug: "pos", text: "The payments are checked only when the sale is paid." },
      { slug: "pos", text: "obop does not check that the drawer was counted." },
      {
        slug: "contacts",
        text: "The erase does not touch the list of placeholders an AI agent holds;",
      },
      {
        slug: "planning",
        text: "No action creates a shift from a template, and a shift has no field that names one.",
      },
      // The one limit of a model card (Fleet's driver). Without the apostrophe of "driver's", which the
      // HTML may write as an entity.
      {
        slug: "fleet",
        text: "status and licence expiry are not checked when a vehicle is assigned.",
      },
    ];
    for (const { slug, text } of folded) {
      const html = await (await request.get(`${base()}/apps/${slug}/`)).text();
      const fold = html.indexOf('<details id="developers"');
      expect(fold, `${slug}: the fold`).toBeGreaterThan(0);
      expect(html.indexOf(text), `${slug}: in the page, after the fold opens`).toBeGreaterThan(
        fold,
      );
      expect(html.slice(0, fold), `${slug}: not above the fold`).not.toContain(text);
      const md = await (await request.get(`${base()}/apps/${slug}.md`)).text();
      const cut = md.indexOf("\n## For developers\n");
      expect(cut, `${slug}: the copy's fold`).toBeGreaterThan(0);
      expect(md.indexOf(text), `${slug}: in the copy, under For developers`).toBeGreaterThan(cut);
      // Under the package heading, the first of the folded part.
      expect(md.indexOf(text), `${slug}: under the package text`).toBeLessThan(
        md.indexOf("\n### Module details\n", cut),
      );
    }
    // What stays on top says what holds without them.
    const eco = await (await request.get(`${base()}/apps/ecommerce.md`)).text();
    expect(eco.slice(0, eco.indexOf("\n## For developers\n"))).toContain(
      "the order stays paid if Stripe refuses. Otherwise you pay it back yourself.",
    );
    const pos = await (await request.get(`${base()}/apps/pos.md`)).text();
    expect(pos.slice(0, pos.indexOf("\n## For developers\n"))).toContain(
      "a paid sale and its lines can no longer be changed, only refunded",
    );
    // On a translated page the list is English, inside the English note.
    const de = await (await request.get(`${base()}/de/apps/pos/`)).text();
    const text = "The payments are checked only when the sale is paid.";
    const at = de.indexOf(text);
    expect(at, "the sentence is on the German page").toBeGreaterThan(
      de.indexOf('<details id="developers"'),
    );
    const note = de.lastIndexOf('class="en-note"', at);
    expect(note, "an English note opens before it").toBeGreaterThan(-1);
    expect(de.slice(note, at), "and is still open").not.toContain("</div>");
    expect(de.slice(note - 40, note), "marked as English").toContain('lang="en"');
    // The Template card of Planning does not say, on a translated page either, that a template is
    // copied into shifts (the product's German text does).
    const plan = await (await request.get(`${base()}/de/apps/planning/`)).text();
    const sentence = "A shift pattern, with a name, start and end times and, optionally, a role.";
    const card = plan.indexOf(sentence);
    expect(card, "the English card is on the German page").toBeGreaterThan(0);
    expect(plan.slice(card - 40, card), "and is marked as English").toContain('lang="en">');
    expect(plan).not.toContain("das in Schichten kopiert wird");
    // The contact's erase says how long an agent's placeholder stands, for the obop mcp command too.
    expect(await (await request.get(`${base()}/apps/contacts.md`)).text()).toContain(
      "through the obop mcp command, the placeholder keeps standing until that command stops.",
    );
  });

  test("the site says obop is below version 1.0, not beta, in the footer, the home page pill and llms.txt", async ({
    request,
  }) => {
    const txt = await (await request.get(`${base()}/llms.txt`)).text();
    expect(txt).toContain("Status: below version 1.0");
    expect(txt).not.toContain("Status: beta");
    const home = await (await request.get(`${base()}/`)).text();
    expect(home).toMatch(/class="pill"[^>]*><i><\/i>\s*Pre-1\.0/);
    expect(home).not.toMatch(/class="pill"[^>]*><i><\/i>\s*Beta/);
    expect(home).toContain("Open-source business platform. Below version 1.0.");
  });

  // The strings are pinned in the site's unit tests (strings.test.ts); this reads the pages as built, so a
  // footer or a pill that is drawn from somewhere else than the language's own strings is found too.
  test("every language's home page says in its own words that obop is below version 1.0, in the footer and the pill", async ({
    request,
  }) => {
    const old = /beta|bêta/i;
    for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
      const m = messages[locale];
      const html = await (
        await request.get(`${base()}${locale === "en" ? "" : `/${locale}`}/`)
      ).text();
      const pill = /class="pill"[^>]*><i><\/i>\s*([^<]*)</.exec(html)?.[1]?.trim();
      expect(pill, `${locale}: the pill`).toBe(m.home.badge);
      expect(pill, `${locale}: the pill`).not.toMatch(old);
      const footer = /<\/a><p>([^<]*)<\/p><p class="fine"/.exec(html)?.[1];
      expect(footer, `${locale}: the footer note`).toBe(m.ui.betaNote);
      expect(footer, `${locale}: the footer note`).not.toMatch(old);
    }
  });

  // Since 2026-12-22 SpaceCorps runs a free trial at obop.dev (OR-53): the header of every page has
  // "Sign in" and "Try it free" (in the language of the page), both to the sign-up app under /app/,
  // its menu for narrow screens has the same two. The home hero and the CRM walkthrough each
  // offer one additional trial link. The primary buttons on app pages still lead to Getting started.
  test("only the header, its menu, industry trials, the home page and the CRM example link to the sign-up app", async ({
    request,
  }) => {
    const toApp = /(?:\bhref="|\]\()(?:https?:\/\/[^/"\s)]+)?(?:\/[a-z]{2})?\/app(?:[/"#?)]|$)/g;
    const count = (text: string) => text.match(toApp)?.length ?? 0;
    // The rule can fail: it finds a link to /app/ in HTML and in Markdown, in any language, relative
    // or absolute, with or without a fragment.
    expect(count('<a class="btn primary" href="/app/">Start free</a>')).toBe(1);
    expect(count("- [Get your own instance](/de/app/)")).toBe(1);
    expect(count('<a href="https://obop.dev/app/">x</a>')).toBe(1);
    expect(count("[x](/app/#s)")).toBe(1);
    expect(count('<a href="/app/">a</a> <a href="/app/">b</a>')).toBe(2);
    expect(count('<a href="/apps/crm/">CRM</a> served under `/app/`')).toBe(0);
    expect(count("[CRM](/apps/crm/)")).toBe(0);

    // Every page, Markdown copy and text file (llms.txt, llms-full.txt) of the built site (the
    // sign-up app's own files under /app/ aside).
    const files: string[] = [];
    const walk = (dir: string) => {
      for (const e of readdirSync(dir, { withFileTypes: true })) {
        const path = join(dir, e.name);
        if (e.isDirectory()) {
          if (path !== join(siteDir, "app")) walk(path);
        } else if (/\.(html|md|txt)$/.test(e.name)) files.push(path);
      }
    };
    walk(siteDir);
    // 7 x 72 pages, each with its Markdown copy.
    expect(files.filter((f) => f.endsWith(".html")).length, "the pages").toBeGreaterThan(500);
    expect(files.filter((f) => f.endsWith(".md")).length, "the Markdown copies").toBeGreaterThan(
      500,
    );
    // A story offers the same trial at the top and bottom, once in Markdown.
    const stories = files.filter((f) =>
      /industries\/[a-z0-9-]+\.md$/.test(f.replaceAll("\\", "/")),
    ).length;
    expect(stories).toBeGreaterThanOrEqual(48);
    const wrong = files.flatMap((f) => {
      const name = f.slice(siteDir.length + 1).replaceAll("\\", "/");
      const path = name.replace(/^[a-z]{2}\//, "");
      const trial = ["index.html", "index.md", "apps/crm/index.html", "apps/crm.md"].includes(path);
      const navigation = name.endsWith(".html") ? 4 : 0;
      const story =
        /^industries\/[a-z0-9-]+(?:\/index\.html|\.md)$/.test(path) &&
        path !== "industries/index.html";
      const want =
        name === "llms-full.txt"
          ? 2 + stories
          : navigation +
            Number(trial) +
            Number(path === "index.html") +
            (story ? (navigation ? 2 : 1) : 0);
      const got = count(readFileSync(f, "utf8"));
      return got === want ? [] : [`${name}: ${got} links to /app/, expected ${want}`];
    });
    expect(wrong, "pages with a wrong number of links to /app/").toEqual([]);

    /** The `href` of every `<a>` whose class has all of `classes`, in the order of the page. */
    const links = (html: string, ...classes: string[]) =>
      [...html.matchAll(/<a\b[^>]*>/g)].flatMap(([tag]) => {
        const cls = (/\bclass="([^"]*)"/.exec(tag)?.[1] ?? "").split(/\s+/);
        return classes.every((c) => cls.includes(c)) ? [/\bhref="([^"]*)"/.exec(tag)?.[1]] : [];
      });
    for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
      const prefix = locale === "en" ? "" : `/${locale}`;
      const start = `${prefix}/docs/getting-started/`;
      const home = await (await request.get(`${base()}${prefix}/`)).text();
      // "Sign in" and then "Try it free", in the page's language, in the bar and in the menu that
      // stands in for it on a narrow screen. `target` keeps the site's own router from taking the
      // click for a page of the site (the sign-up app is another app).
      for (const place of ["head-cta", "menu-cta"]) {
        const cta = new RegExp(`<div class="${place}"[^>]*>([\\s\\S]*?)</div>`).exec(home)?.[1];
        expect(cta, `${locale}: ${place}`).toBeDefined();
        const two = [...cta!.matchAll(/<a\b([^>]*)>([\s\S]*?)<\/a>/g)].map(([, attrs, text]) => ({
          href: /\bhref="([^"]*)"/.exec(attrs!)?.[1],
          target: /\btarget="([^"]*)"/.exec(attrs!)?.[1],
          text: text!.trim(),
        }));
        expect(two, `${locale}: ${place}`).toEqual([
          { href: "/app/#sign-in", target: "_self", text: messages[locale].ui.signIn },
          { href: "/app/", target: "_self", text: messages[locale].ui.tryFree },
        ]);
      }
      // The first and last sections offer the trial. The pricing section links to self-hosting.
      expect(links(home, "btn", "primary", "large"), `${locale}: the home page`).toEqual([
        "/app/",
        start,
      ]);
      expect(links(home, "btn", "large", "light"), `${locale}: the closing band`).toEqual([
        "/app/",
      ]);
      expect(
        links(home, "btn", "large").slice(0, 3),
        `${locale}: the first three calls to action`,
      ).toEqual(["/app/", start, `${prefix}/apps/`]);
      const pricing = await (await request.get(`${base()}${prefix}/pricing/`)).text();
      expect(links(pricing, "btn", "primary", "large"), `${locale}: pricing`).toEqual([start]);
      expect((await request.get(`${base()}${start}`)).status(), start).toBe(200);
    }
  });

  test("on every app page, in every language, the hero's button of a built-in app and the Get box's pill lead to Getting started in the page language, in the page and in its Markdown copy", async ({
    request,
  }) => {
    // What the test above does not say: it counts the links to /app/; this one says where the two
    // buttons of an app page do lead (a built-in app's hero button, a marketplace app's pill in the
    // Get box; the hero's button of a marketplace app jumps to the box, on the same page).
    const hrefs = (html: string, cls: string) =>
      [...html.matchAll(/<a\b[^>]*>/g)].flatMap(([tag]) => {
        const classes = (/\bclass="([^"]*)"/.exec(tag)?.[1] ?? "").split(/\s+/);
        return classes.includes(cls) ? [/\bhref="([^"]*)"/.exec(tag)?.[1]] : [];
      });
    let checked = 0;
    let pills = 0;
    for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
      const s = messages[locale].apps.store;
      const prefix = locale === "en" ? "" : `/${locale}`;
      const start = `${prefix}/docs/getting-started/`;
      // The sitemap of the language lists the 30 app pages: the loop below cannot be an empty one.
      const listed = (await pagesOf(request, locale)).filter((u) => /\/apps\/[^/]+\/$/.test(u));
      expect(listed.length, `${locale}: app pages in the sitemap`).toBe(30);
      for (const app of APP_COPY) {
        // The page's address: the two built-in apps with a plain name are Contacts and Products.
        const slug =
          app.id === "base"
            ? "contacts"
            : app.id === "product"
              ? "products"
              : app.id.replaceAll("_", "-");
        const builtin = (BUILTIN_IDS as readonly string[]).includes(app.id);
        const where = `${locale} ${slug}`;
        expect(listed, `${where}: it is in the sitemap`).toContain(`${prefix}/apps/${slug}/`);
        const html = await (await request.get(`${base()}${prefix}/apps/${slug}/`)).text();
        expect(hrefs(html, "app-primary"), `${where}: the hero's button`).toEqual([
          builtin ? start : "#get",
        ]);
        expect(hrefs(html, "app-pill"), `${where}: the pill of the Get box`).toEqual(
          builtin ? [] : [start],
        );
        if (!builtin) pills++;
        const md = await (await request.get(`${base()}${prefix}/apps/${slug}.md`)).text();
        expect(md, `${where}: the Markdown copy`).toContain(
          `[${builtin ? s.open : s.openObop}](${start})`,
        );
        checked++;
      }
    }
    // 30 apps (7 built in, 23 from the marketplace) in 7 languages: 210 pages, and a Get pill on 161.
    expect(checked, "app pages in all languages").toBe(30 * 7);
    expect(pills, "pills of the Get box").toBe(23 * 7);
  });

  test("security.txt and humans.txt", async ({ request }) => {
    const sec = await (await request.get(`${base()}/.well-known/security.txt`)).text();
    expect(sec).toMatch(/^Contact: https:\/\/.+$/m);
    expect(sec).toMatch(/^Expires: \d{4}-\d\d-\d\dT/m);
    expect((await request.get(`${base()}/humans.txt`)).status()).toBe(200);
  });

  test("every English page has title, description, canonical, language, one h1 and alternates", async ({
    request,
  }) => {
    const paths = await pagesOf(request, "en");
    expect(paths.length).toBeGreaterThan(60);
    const titles = new Set<string>();
    for (const p of paths) {
      const html = await (await request.get(`${base()}${p}`)).text();
      const title = /<title>([^<]+)<\/title>/.exec(html)?.[1];
      expect(title, `${p} title`).toBeTruthy();
      expect(titles.has(title!), `${p} duplicate title ${title}`).toBe(false);
      titles.add(title!);
      expect(html, `${p} description`).toMatch(/<meta name="description" content="[^"]{30,}/);
      expect(html, `${p} canonical`).toMatch(/<link rel="canonical" href="https?:\/\/[^"]+">/);
      expect(html, `${p} lang`).toMatch(/<html lang="en"/);
      expect((html.match(/<h1[ >]/g) ?? []).length, `${p} h1`).toBe(1);
      expect(html, `${p} og:image`).toContain('property="og:image"');
      expect(html, `${p} markdown alternate`).toMatch(/rel="alternate" type="text\/markdown"/);
      expect(html, `${p} landmarks`).toMatch(/<main[ >]/);
    }
  });

  test("structured data parses and has the types search engines and agents look for", async ({
    page,
  }) => {
    const types = async (path: string) => {
      await page.goto(`${base()}${path}`);
      const raw = await page.locator('script[type="application/ld+json"]').allTextContents();
      expect(raw.length, path).toBeGreaterThan(0);
      return raw.map((r) => JSON.parse(r)["@type"] as string);
    };
    const home = await types("/");
    expect(home).toEqual(
      expect.arrayContaining(["Organization", "WebSite", "SoftwareApplication", "FAQPage"]),
    );
    const site = JSON.parse(
      (await page.locator('script[type="application/ld+json"]').allTextContents()).find((r) =>
        r.includes("WebSite"),
      )!,
    );
    // No SearchAction: crawlers fetched its template address literally.
    expect(site.potentialAction).toBeUndefined();
    expect(await types("/apps/crm/")).toEqual(
      expect.arrayContaining(["BreadcrumbList", "SoftwareApplication"]),
    );
    // There is one obop and no edition: an app's offer is free and says nothing else (a sentence
    // about "the open-source edition" was English on every translated page, and implied a second one).
    for (const path of ["/apps/crm/", "/apps/helpdesk/", "/sv/apps/sign/"]) {
      await page.goto(`${base()}${path}`);
      const ld = (await page.locator('script[type="application/ld+json"]').allTextContents()).map(
        (r) => JSON.parse(r),
      );
      const app = ld.find((x) => x["@type"] === "SoftwareApplication");
      expect(app.offers, `${path}: the offer`).toEqual({
        "@type": "Offer",
        price: "0",
        priceCurrency: "EUR",
      });
    }
    expect(await types("/docs/agents/")).toEqual(
      expect.arrayContaining(["BreadcrumbList", "TechArticle"]),
    );
    expect(await types("/pricing/")).toEqual(expect.arrayContaining(["FAQPage"]));
    expect(await types("/blog/")).toEqual(expect.arrayContaining(["BreadcrumbList", "Blog"]));
    expect(await types("/blog/e-invoicing-for-germany-and-sweden/")).toEqual(
      expect.arrayContaining(["BreadcrumbList", "BlogPosting"]),
    );
  });

  test("the blog has an RSS feed that every page links to", async ({ page, request }) => {
    const r = await request.get(`${base()}/blog/feed.xml`);
    expect(r.status()).toBe(200);
    const feed = await r.text();
    expect(feed).toMatch(/^<\?xml version="1.0" encoding="UTF-8"\?>\n<rss version="2.0"/);
    expect(feed).toContain("/blog/e-invoicing-for-germany-and-sweden/</link>");
    await page.goto(`${base()}/docs/`);
    await expect(page.locator('link[rel="alternate"][type="application/rss+xml"]')).toHaveAttribute(
      "href",
      "/blog/feed.xml",
    );
  });

  test("social cards exist as PNG files", async ({ request }) => {
    for (const p of [
      "/og/en/home.png",
      "/og/en/docs/agents.png",
      "/og/de/home.png",
      "/og/default.png",
      "/apple-touch-icon.png",
    ]) {
      const r = await request.get(`${base()}${p}`);
      expect(r.status(), p).toBe(200);
      const b = await r.body();
      expect(b.subarray(1, 4).toString(), p).toBe("PNG");
    }
  });
});

test.describe("accessibility", () => {
  const samples = [
    "/",
    "/apps/",
    "/apps/crm/",
    "/apps/helpdesk/",
    "/docs/",
    "/docs/agents/mcp/",
    "/pricing/",
    "/search/",
    "/404.html",
    "/de/",
    "/fi/apps/",
    "/sv/apps/invoicing/",
    "/apps/accounting/",
    "/pl/apps/manufacturing/",
    "/marketplace/",
    "/assistant/",
    "/fr/docs/assistant/",
  ];

  test("sample pages: named controls, heading order, landmarks, unique ids, image alt, language", async ({
    page,
  }) => {
    for (const path of samples) {
      await page.goto(`${base()}${path}`);
      expect(await unnamedControls(page, { strict: true }), `${path} controls`).toEqual([]);
      const problems = await page.evaluate(() => {
        const out: string[] = [];
        if (!document.documentElement.lang) out.push("no lang");
        const heads = [...document.querySelectorAll("h1,h2,h3,h4,h5,h6")].map((h) =>
          Number(h.tagName[1]),
        );
        if (heads[0] !== 1) out.push(`first heading is h${heads[0]}`);
        for (let i = 1; i < heads.length; i++)
          if (heads[i]! - heads[i - 1]! > 1)
            out.push(`heading jumps h${heads[i - 1]} to h${heads[i]}`);
        for (const sel of ["header", "nav", "main", "footer"])
          if (!document.querySelector(sel)) out.push(`no <${sel}>`);
        const ids = new Map<string, number>();
        document.querySelectorAll("[id]").forEach((e) => ids.set(e.id, (ids.get(e.id) ?? 0) + 1));
        for (const [id, n] of ids) if (n > 1) out.push(`duplicate id ${id}`);
        document.querySelectorAll("img").forEach((i) => {
          if (!i.hasAttribute("alt")) out.push("img without alt");
        });
        document.querySelectorAll("svg[role=img]").forEach((s) => {
          if (!s.getAttribute("aria-label")) out.push("svg role=img without label");
        });
        const unlabeledNav = [...document.querySelectorAll("nav")].filter(
          (n) => !n.getAttribute("aria-label") && !n.getAttribute("aria-labelledby"),
        );
        if (unlabeledNav.length) out.push("nav without a label");
        return out;
      });
      expect(problems, path).toEqual([]);
    }
  });

  // The two walks below visit every apps page and take from several seconds to a minute and a half (the
  // Tab walk the most: 24 walks, six paths forward and back at two widths, 1.6 minutes in bundled
  // Chromium), where the repository's limit is 30 s a test. A limit set in a test's body (test.setTimeout) does not cover
  // its fixtures, and one slow start of a page in system Chrome used up the default before the body began:
  // so the limit is set for the group, like that of the sweeps further down.
  test.describe("walks over the apps pages", () => {
    test.describe.configure({ timeout: 240_000 });

    test("every apps page has the same sound structure, in its own language, with one small script", async ({
      page,
      request,
    }) => {
      let checked = 0;
      for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
        const urls = (await pagesOf(request, locale)).filter((u) => /\/apps\/(.+\/)?$/.test(u));
        expect(urls.length, `${locale} apps pages`).toBe(31);
        for (const url of urls) {
          await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
          const problems = await page.evaluate((htmlLang) => {
            const out: string[] = [];
            if (document.documentElement.lang !== htmlLang)
              out.push(`html lang ${document.documentElement.lang}, not ${htmlLang}`);
            const heads = [...document.querySelectorAll("h1,h2,h3,h4,h5,h6")].map((h) =>
              Number(h.tagName[1]),
            );
            if (heads.filter((h) => h === 1).length !== 1) out.push("not exactly one h1");
            if (heads[0] !== 1) out.push(`first heading is h${heads[0]}`);
            for (let i = 1; i < heads.length; i++)
              if (heads[i]! - heads[i - 1]! > 1)
                out.push(`heading jumps h${heads[i - 1]} to h${heads[i]}`);
            const ids = new Map<string, number>();
            document
              .querySelectorAll("[id]")
              .forEach((e) => ids.set(e.id, (ids.get(e.id) ?? 0) + 1));
            for (const [id, n] of ids) if (n > 1) out.push(`duplicate id ${id}`);
            for (const n of document.querySelectorAll("nav"))
              if (!n.getAttribute("aria-label") && !n.getAttribute("aria-labelledby"))
                out.push("nav without a label");
            const control = "a[href], button, input, select, textarea, summary";
            for (const el of document.querySelectorAll(control))
              if (el.parentElement?.closest("a[href], button"))
                out.push(`nested control ${el.outerHTML.slice(0, 60)}`);
            for (const el of document.querySelectorAll("main [lang]"))
              if (el.getAttribute("lang") !== "en")
                out.push(`unexpected lang ${el.getAttribute("lang")} on ${el.tagName}`);
            for (const sc of document.querySelectorAll("script[src]"))
              if (sc.getAttribute("src") !== "/site/site.js")
                out.push(`script ${sc.getAttribute("src")}`);
            if (document.querySelector("script[type=module]")) out.push("module script");
            // The English that a translated page carries is marked as English, on every page: the
            // purpose (the lead and the rest), the package text and the descriptions in the field tables.
            if (htmlLang !== "en" && document.querySelector(".app-page")) {
              if (document.querySelector(".app-purpose")?.getAttribute("lang") !== "en")
                out.push("the purpose is not marked lang=en");
              for (const rest of document.querySelectorAll(".app-purpose-rest"))
                if (rest.getAttribute("lang") !== "en")
                  out.push("the rest of the purpose is not marked lang=en");
              const notes = document.querySelectorAll("#developers .en-note");
              if (notes.length === 0) out.push("no English note in the technical part");
              for (const n of notes)
                if (n.getAttribute("lang") !== "en")
                  out.push("an English note is not marked lang=en");
              for (const t of document.querySelectorAll("#developers table")) {
                if (t.querySelectorAll("thead th").length !== 7) continue; // the field tables
                for (const td of t.querySelectorAll("tbody tr td:last-child"))
                  if (td.querySelector(':scope > span[lang="en"]')?.textContent !== td.textContent)
                    out.push(
                      `a field description is not marked lang=en: ${td.textContent?.slice(0, 30)}`,
                    );
              }
            }
            return out;
          }, messages[locale].htmlLang);
          expect(problems, `${locale} ${url}`).toEqual([]);
          // Every control has a name, on every apps page (strict: text under aria-hidden is no name).
          expect(
            await unnamedControls(page, { strict: true }),
            `${locale} ${url} unnamed controls`,
          ).toEqual([]);
          checked++;
        }
      }
      expect(checked).toBe(7 * 31);
    });

    test("the apps pages show a focus ring on every stop of a Tab walk, forward and back, and the focused control is never under the header", async ({
      page,
    }) => {
      // The site scrolls smoothly, and the walk waits for the page to stop moving before it reads
      // where the focused control is: with reduced motion (which the site honours) the scroll is a
      // jump, so what is read does not depend on how long a smooth scroll takes on a slow runner.
      // So this walk never runs with smooth scrolling: whether a focused control is ever under the
      // header while a smooth scroll is still moving, for a visitor who has not asked for reduced
      // motion, is not tested by any test of this file.
      await page.emulateMedia({ reducedMotion: "reduce" });
      for (const width of [1440, 375]) {
        await page.setViewportSize({ width, height: 900 });
        // The second number of each pass is the number of controls of main that are drawn on it (the
        // same at both widths): the walk must make at least that many stops.
        for (const [path, atLeast, reach] of [
          ["/apps/", 30, null],
          ["/apps/helpdesk/", 10, null],
          ["/apps/accounting/", 11, null],
          // A second pass with everything outside the technical part opened (the "Information" row,
          // the folds of the cards): the walk above only stops on what is drawn, so the links of the
          // information list and the buttons of the folds were out of its reach once they were behind
          // a tap. Each of these walks must stop on the controls
          // named here, and on every control of main that is drawn.
          ["/apps/helpdesk/", 12, ["A AGPL-3.0-only", "A packages/helpdesk.toml", "BUTTON"]],
          [
            "/apps/accounting/",
            13,
            [
              "A AGPL-3.0-only",
              "A packages/accounting.toml",
              "BUTTON",
              "SUMMARY Show 4 more actions",
            ],
          ],
          ["/apps/invoicing/", 10, ["A AGPL-3.0-only", "A crates/modules/invoicing"]],
        ] as const) {
          for (const key of ["Tab", "Shift+Tab"] as const) {
            await page.goto(`${base()}${path}`);
            const seen: string[] = [];
            if (reach)
              expect(await openFolds(page, false), `${path}: folds to open`).toBeGreaterThan(0);
            let stops = 0;
            // Every control of main that is drawn gets a number, in one call, so that the walk records
            // WHICH control took the focus and not how many stops there were: a count is met by a
            // control visited twice (a pass through the footer and the header comes back to main), and
            // a control the Tab key cannot reach would go unseen.
            const drawn = await page.evaluate(() => {
              const controls = [
                ...document.querySelectorAll<HTMLElement>(
                  "main a[href], main summary, main button:not([disabled])",
                ),
              ].filter((el) => el.getClientRects().length > 0 && el.checkVisibility());
              controls.forEach((el, i) => (el.dataset.walk = String(i)));
              return controls.map(
                (el) => `${el.tagName} ${(el.textContent ?? "").trim().slice(0, 30)}`,
              );
            });
            const expected = drawn.length;
            const reached = new Set<number>();
            // The walk ends when every control of main has had its turn (plus the header's and the
            // footer's on the way), or when it comes round to one it has already had, not after a
            // fixed number of presses: this is the slowest test of the file, and a slower runner has
            // more room that way. The cap is only a stop for a walk that is lost.
            for (let i = 0; i < 120 && reached.size < expected; i++) {
              await page.keyboard.press(key);
              // The browser scrolls the focused control into view, smoothly where the page asks for it:
              // measure where it comes to rest, not where it passes.
              await page.evaluate(
                () =>
                  new Promise<void>((done) => {
                    let last = -1;
                    let still = 0;
                    const tick = () => {
                      still = window.scrollY === last ? still + 1 : 0;
                      last = window.scrollY;
                      if (still >= 3) done();
                      else requestAnimationFrame(tick);
                    };
                    tick();
                  }),
              );
              const stop = await page.evaluate(() => {
                const el = document.activeElement as HTMLElement | null;
                if (!el || !el.closest("main")) return null;
                const cs = getComputedStyle(el);
                const r = el.getBoundingClientRect();
                // The ring is drawn outside the box by its offset and its width.
                const reach = parseFloat(cs.outlineOffset) + parseFloat(cs.outlineWidth);
                return {
                  what: `${el.tagName} ${(el.textContent ?? "").trim().slice(0, 30)}`,
                  walk: el.dataset["walk"] ?? null,
                  style: cs.outlineStyle,
                  width: parseFloat(cs.outlineWidth),
                  left: r.left - reach,
                  right: r.right + reach,
                  top: r.top,
                  header: document.querySelector(".site-header")!.getBoundingClientRect().bottom,
                  screen: document.documentElement.clientWidth,
                };
              });
              if (!stop) continue;
              stops++;
              seen.push(stop.what);
              const where = `${path}${reach ? " with its folds open" : ""} at ${width}px (${key}): ${stop.what}`;
              expect(stop.style, where).not.toBe("none");
              expect(stop.width, where).toBeGreaterThanOrEqual(2);
              expect(stop.left, `${where} ring starts on screen`).toBeGreaterThanOrEqual(0);
              expect(stop.right, `${where} ring ends on screen`).toBeLessThanOrEqual(stop.screen);
              // Going back scrolls a control in from above: the sticky header must not cover it.
              expect(stop.top, `${where} is under the header`).toBeGreaterThanOrEqual(
                stop.header - 0.5,
              );
              // A control it has already had: the walk has come round, and nothing more is new.
              if (stop.walk !== null) {
                if (reached.has(Number(stop.walk))) break;
                reached.add(Number(stop.walk));
              }
            }
            // The controls the walk never stopped on come first: they are named, where the count that
            // follows only says that there were fewer stops than the page has controls.
            expect(
              drawn.filter((_, i) => !reached.has(i)),
              `${path}${reach ? " with its folds open" : ""} at ${width}px (${key}): the controls of main that the walk never stopped on`,
            ).toEqual([]);
            expect(stops, `${path} stops in main (${key})`).toBeGreaterThanOrEqual(atLeast);
            for (const control of reach ?? [])
              expect(
                seen.some((what) => what.startsWith(control)),
                `${path} with its folds open at ${width}px (${key}): the walk stops on "${control}" (it stopped on: ${seen.join(" | ")})`,
              ).toBe(true);
          }
        }
      }
    });
  });

  test("no tabindex above zero on the apps pages", async ({ page }) => {
    for (const path of ["/apps/", "/apps/helpdesk/", "/apps/accounting/", "/sv/apps/hr/"]) {
      await page.goto(`${base()}${path}`);
      const positive = await page.evaluate(() =>
        [...document.querySelectorAll("[tabindex]")]
          .filter((e) => Number(e.getAttribute("tabindex")) > 0)
          .map((e) => e.outerHTML.slice(0, 60)),
      );
      expect(positive, path).toEqual([]);
    }
  });

  test("with reduced motion the apps pages do not animate", async ({ page }) => {
    const durations = () =>
      page.evaluate(() => {
        const out: Record<string, number> = {};
        for (const sel of [
          ".store-tile",
          ".store-chev",
          ".app-primary",
          ".app-pill",
          ".app-more > summary",
          ".app-dev > summary",
          ".app-dev > summary::after",
        ]) {
          const [base, pseudo] = sel.split("::");
          const el = document.querySelector(base!);
          if (!el) continue;
          const cs = getComputedStyle(el, pseudo ? `::${pseudo}` : null);
          out[sel] = Math.max(
            ...cs.transitionDuration
              .split(",")
              .map((d) => parseFloat(d) * (d.includes("ms") ? 1 : 1000)),
          );
        }
        return out;
      });
    // Not vacuous: without the preference something does transition.
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.goto(`${base()}/apps/`);
    expect(Math.max(...Object.values(await durations()))).toBeGreaterThan(50);
    for (const path of ["/apps/", "/apps/helpdesk/", "/apps/accounting/"]) {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.goto(`${base()}${path}`);
      const d = await durations();
      for (const [sel, ms] of Object.entries(d)) expect(ms, `${path} ${sel}`).toBeLessThan(50);
    }
  });

  test("the apps CSS uses logical properties only", async () => {
    // RTL is out of scope, but adding it must be a layout review, not a rewrite (SITE.md).
    const physical =
      /\b(?:margin|padding|border)-(?:left|right|top|bottom)\b|(?:^|[\s;{])(?:left|right|top|bottom)\s*:|(?:^|[\s;{])(?:min-|max-)?(?:width|height)\s*:|text-align\s*:\s*(?:left|right)|\bfloat\s*:\s*(?:left|right)/;
    for (const file of ["apps.css", "app-page.css", "mockup.css"]) {
      const css = readFileSync(
        join(workspace, "web/apps/site/.vitepress/theme", file),
        "utf8",
      ).replace(/\/\*[\s\S]*?\*\//g, "");
      const bad = css.split("\n").filter((l) => physical.test(l));
      expect(bad, file).toEqual([]);
    }
  });

  test("on a touch screen every control the apps pages add is at least 44 px", async ({
    browser,
  }) => {
    const context = await browser.newContext({
      viewport: { width: 390, height: 844 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await context.newPage();
    const small: string[] = [];
    let measured = 0;
    const reached: string[] = [];
    // Each page twice: as it arrives, and with everything outside the technical part opened (the
    // "Information" row, the folds of the cards), so that what is one tap away is held to 44 px as
    // well: the links of the information list and the cards' folds (the copy button is drawn).
    for (const folds of ["closed", "open"] as const)
      for (const path of ["/apps/", "/apps/helpdesk/", "/apps/invoicing/", "/apps/accounting/"]) {
        await page.goto(`${base()}${path}`);
        if (folds === "open" && (await openFolds(page, false)) === 0) continue; // the index has none
        const walk = await page.evaluate((p) => {
          const out: string[] = [];
          const seen: string[] = [];
          for (const el of document.querySelectorAll("main a, main summary, main button")) {
            // Inside a closed fold (the technical part) nothing can be tapped. The summary of a
            // closed fold is the one thing of it that can, so it is measured (it was skipped, as its
            // own fold was closed).
            const fold = [
              ...(function* () {
                for (
                  let n =
                    el.tagName === "SUMMARY" ? el.parentElement!.parentElement : el.parentElement;
                  n;
                  n = n.parentElement
                )
                  yield n;
              })(),
            ].find((n) => n.tagName === "DETAILS" && !(n as HTMLDetailsElement).open);
            if (fold) continue;
            const r = el.getBoundingClientRect();
            if (r.width === 0 || r.height === 0) continue;
            seen.push(`${el.tagName} ${(el.textContent ?? "").trim().slice(0, 24)}`);
            if (r.height < 43.9 || r.width < 43.9)
              out.push(
                `${p} ${el.tagName} "${(el.textContent ?? "").trim().slice(0, 24)}" ${Math.round(r.width)}x${r.height.toFixed(1)}`,
              );
          }
          return { out, seen };
        }, `${path} (folds ${folds})`);
        small.push(...walk.out);
        measured += walk.seen.length;
        if (folds === "open") reached.push(...walk.seen.map((what) => `${path} ${what}`));
      }
    // Not vacuous: the second pass measured the controls that are one tap away.
    for (const control of [
      "/apps/helpdesk/ A AGPL-3.0-only",
      "/apps/helpdesk/ A packages/helpdesk.toml",
      "/apps/helpdesk/ BUTTON",
      "/apps/invoicing/ A crates/modules/invoicing",
      "/apps/accounting/ SUMMARY Show 4 more actions",
      "/apps/accounting/ SUMMARY Show 5 more things it ke",
      "/apps/accounting/ SUMMARY Information",
      "/apps/accounting/ SUMMARY For developers",
    ])
      expect(
        reached.some((what) => what.startsWith(control)),
        `the walk with the folds open measures "${control}"`,
      ).toBe(true);
    expect(measured, "controls measured in the two passes").toBeGreaterThan(80);
    // There is no hover to reveal the copy button of the install box: it is drawn, not transparent.
    for (const path of ["/apps/helpdesk/", "/sv/apps/sign/"]) {
      await page.goto(`${base()}${path}`);
      const copy = await page.locator(".app-getbox button.copy").evaluate((el) => ({
        opacity: getComputedStyle(el).opacity,
        hover: matchMedia("(hover: none)").matches,
      }));
      expect(copy, `${path} copy button on a touch screen`).toEqual({ opacity: "1", hover: true });
    }
    await context.close();
    expect(small).toEqual([]);
  });

  test("in its row the information list keeps label and value on one line on a phone, a path or a file name goes under its label, and a row's chevron sits beside its heading at the normal text size", async ({
    page,
    browser,
  }) => {
    // The row has padding of its own: with the value's old room (12rem) the pair needed 336 px and had
    // 317 on a 390 px phone, so every value dropped under its label (seven taller lines). At 390 and
    // 375 px label and value share a line, as they did before the list was in a row. The exception is
    // a value in code type, a module path or a package file: at 9rem it had no room beside its label
    // and a file name was cut in the middle ("email_marketing.toml"), so it keeps the old 12rem and
    // goes under its label, where it fits whole at the normal text size (the next test holds that it
    // is never cut; at 200 percent text a name wider than the whole line breaks inside, and the one
    // after that holds that no value ends past its card).
    let pairs = 0;
    let codeUnder = 0;
    for (const width of [390, 375]) {
      await page.setViewportSize({ width, height: 844 });
      for (const path of ["/apps/invoicing/", "/apps/helpdesk/", "/sv/apps/crm/", "/de/apps/hr/"]) {
        await page.goto(`${base()}${path}`);
        await page.locator("#information").click();
        const rows = await page.evaluate(() =>
          [...document.querySelectorAll(".app-info > div")].map((row) => {
            const label = row.querySelector("dt")!;
            const value = row.querySelector("dd")!;
            const range = document.createRange();
            range.selectNodeContents(value);
            // The first line of the value against the label's: an inline box, not the block.
            const first = range.getClientRects()[0] ?? value.getBoundingClientRect();
            return {
              label: (label.textContent ?? "").trim(),
              code: !!value.querySelector(".mono"),
              under: value.getBoundingClientRect().top >= label.getBoundingClientRect().bottom - 1,
              beside: first.left > label.getBoundingClientRect().left + 40,
            };
          }),
        );
        expect(
          rows.filter((r) => !r.code && (r.under || !r.beside)).map((r) => r.label),
          `${path} at ${width}px: values that dropped under their label`,
        ).toEqual([]);
        codeUnder += rows.filter((r) => r.code && r.under).length;
        expect(
          rows.filter((r) => r.code && !r.under && !r.beside).map((r) => r.label),
          `${path} at ${width}px: a path that is neither beside nor under its label`,
        ).toEqual([]);
        pairs += rows.length;
      }
    }
    expect(pairs, "pairs of label and value measured").toBeGreaterThan(40);
    expect(codeUnder, "paths and file names under their label").toBeGreaterThanOrEqual(8);
    // The chevron of a row sits beside the heading on every phone at the normal text size, the
    // 320 px one too (it sat under the heading there: the rule was written for 200 percent text). It
    // drops under the heading only where the row is very narrow in rem, so that the longest word of
    // a row label keeps the line: at 200 percent text on a phone.
    // Read from the drawn boxes as well as from the declared direction: beside also means that the
    // heading keeps one line (a label that wraps beside its chevron is the longest word not having
    // the line), counted as the height of the heading in lines of its own.
    const layout = (p: import("@playwright/test").Page) =>
      p.evaluate(() =>
        [...document.querySelectorAll("details.app-row > summary")].map((s) => {
          const h2 = s.querySelector("h2")!;
          return {
            direction: getComputedStyle(s).flexDirection,
            lines: Math.round(
              h2.getBoundingClientRect().height / parseFloat(getComputedStyle(h2).lineHeight),
            ),
          };
        }),
      );
    for (const width of [320, 360, 390]) {
      await page.setViewportSize({ width, height: 800 });
      await page.goto(`${base()}/es/apps/crm/`);
      expect(await layout(page), `${width}px at the normal text size`).toEqual([
        { direction: "row", lines: 1 },
        { direction: "row", lines: 1 },
      ]);
    }
    const large = await pageWithTextSize(browser, 200, { width: 375, height: 800 });
    try {
      await large.page.goto(`${base()}/es/apps/crm/`);
      expect(
        (await layout(large.page)).map((r) => r.direction),
        "375 px at 200 percent text",
      ).toEqual(["column", "column"]);
    } finally {
      await large.context.close();
    }
  });

  test("in its row no value of the information list is cut inside a word or wider than its box, at the normal text size and at 200 percent", async ({
    page,
    browser,
  }) => {
    // The values in code type are the long ones: a package file ("email_marketing.toml",
    // "subscriptions.toml") had 146 to 173 px beside its label and was cut in the middle of its name.
    // A value that does not fit beside its label goes under it, and at the normal text size no word
    // of the list is cut. At 200 percent text a file name or a maturity word ("Eksperymentalny")
    // can be wider than the whole line (360 px of 222 on a 320 px phone): it breaks inside, and every
    // word that does fit stays whole. What no label or value may do, at any size, is end past the
    // list (the label's room, `clamp(8rem, 32%, 10rem)`, is wider than the list at 200 percent on a
    // 320 px phone: Finnish "Yhteensopivuus" ended 23 px past it and Spanish "Compatibilidad" 11 px):
    // the next test measures that, and the break places of a file name, at 150 and 200 percent for
    // the pages whose names are the longest.
    let values = 0;
    let wideWords = 0;
    const whole = async (
      p: import("@playwright/test").Page,
      path: string,
      where: string,
      large = false,
    ) => {
      await p.goto(`${base()}${path}`);
      await openFolds(p, false);
      const { cut, wide } = await brokenWords(p, ".app-info dd", large);
      expect(cut, `${where} ${path}: words of the list cut across two lines`).toEqual([]);
      wideWords += wide;
      const outside = await p.evaluate(() => {
        const list = document.querySelector<HTMLElement>(".app-info")!;
        const edge = list.getBoundingClientRect().right;
        return [...list.querySelectorAll<HTMLElement>("dt, dd")]
          .filter((el) => {
            const range = document.createRange();
            range.selectNodeContents(el);
            const right = Math.max(...[...range.getClientRects()].map((r) => r.right));
            return el.scrollWidth > el.clientWidth + 1 || right > edge + 0.5;
          })
          .map((el) => (el.textContent ?? "").trim());
      });
      expect(
        outside,
        `${where} ${path}: labels or values wider than their box or ending past the list`,
      ).toEqual([]);
      values += await p.locator(".app-info dd").count();
    };
    for (const width of [390, 360, 320]) {
      await page.setViewportSize({ width, height: 800 });
      for (const path of [
        "/apps/email-marketing/",
        "/apps/subscriptions/",
        "/apps/helpdesk/",
        "/apps/field-service/",
      ])
        await whole(page, path, `${width}px`);
    }
    for (const [width, paths] of [
      [320, ["/apps/helpdesk/", "/pl/apps/sign/", "/apps/email-marketing/"]],
      [360, ["/apps/accounting/", "/pl/apps/sign/", "/apps/subscriptions/"]],
      [375, ["/apps/helpdesk/", "/de/apps/hr/"]],
    ] as const) {
      const large = await pageWithTextSize(browser, 200, { width, height: 800 });
      try {
        for (const path of paths) await whole(large.page, path, `${width}px at 200 percent`, true);
      } finally {
        await large.context.close();
      }
    }
    expect(values, "values of the list measured").toBeGreaterThan(80);
    expect(
      wideWords,
      "words wider than their box at 200 percent (they break inside)",
    ).toBeGreaterThan(0);
  });

  // The limit is set for the group, as the file's own comment above the walks says (a limit set in a
  // test's body does not cover its fixtures): 35 page loads at 200 percent and 18 at 150 percent
  // are more than the repository's 30 s a test.
  test.describe("the Information row at large text sizes", () => {
    test.describe.configure({ timeout: 120_000 });

    test("at 150 and 200 percent text, with the Information row open, no label or value leaves its card, a file name breaks only where it has a break place, and the page does not scroll sideways", async ({
      browser,
    }) => {
      // The hero test below measured the width of the page at 200 percent when the information list was
      // open on the page; the list is in a closed row now, so that test no longer sees what runs out of
      // its card. This one opens the row and measures the same two numbers (the page's content over its
      // box, and over the screen), and for every label and every value both its box and its text against
      // the list's right edge (a label's room is `clamp(8rem, 32%, 10rem)`: 256 px at 200 percent, in a
      // list of 222 px on a 320 px phone). At 200 percent (32 px text) that is 320, 360 and 390 px on the
      // pages whose names are the longest, and on the 18 pages of the hero test at 320 px. At 150 percent
      // (24 px) it is the same longest pages at the same three widths: a package file name is drawn in
      // parts ("packages/", "email_marketing", ".toml", with a `<wbr>` between them) and no part of it may
      // be cut across two lines unless the part is itself wider than the line (at 200 percent on a 320 px
      // phone "email_marketing" is 270 px of 222). Without the break before ".toml" the part ".toml" is
      // drawn on two lines at 150 percent on 320 px (68 px in a line of 238). A copied file name is the
      // name: the selection has no character the break places added.
      const long = [
        "/apps/email-marketing/",
        "/apps/subscriptions/",
        "/apps/field-service/",
        "/apps/manufacturing/",
        "/apps/appointments/",
        "/pl/apps/sign/",
      ];
      // The pages of the hero test at 320 px with 32 px text (its own list, copied: its body stays as it is).
      const hero = [
        "/apps/accounting/",
        "/apps/helpdesk/",
        "/apps/manufacturing/",
        "/apps/appointments/",
        "/apps/subscriptions/",
        "/apps/connectors/",
        "/apps/dashboards/",
        "/apps/documents/",
        "/apps/ecommerce/",
        "/apps/knowledge/",
        "/de/apps/accounting/",
        "/fr/apps/accounting/",
        "/pl/apps/accounting/",
        "/fi/apps/email-marketing/",
        "/fi/apps/website/",
        "/pl/apps/projects/",
        "/pl/apps/hr/",
        // The hero test's last page at 320 px (its other branch, for the sizes that are not 32 px at 390).
        "/de/apps/field-service/",
      ];
      // The languages with the longest label words, at the narrowest screen: Finnish "Yhteensopivuus",
      // Spanish "Compatibilidad".
      const labels = ["/fi/apps/crm/", "/es/apps/crm/"];
      const offenders: string[] = [];
      let measured = 0;
      let values = 0;
      let wideParts = 0;
      let copyChecks = 0;
      for (const [percent, widths] of [
        [200, [320, 360, 390]],
        [150, [320, 360, 390]],
      ] as const) {
        for (const width of widths) {
          const large = await pageWithTextSize(browser, percent, { width, height: 844 });
          try {
            const pages =
              percent === 200 && width === 320 ? [...new Set([...long, ...hero, ...labels])] : long;
            for (const path of pages) {
              await large.page.goto(`${base()}${path}`);
              // Hyphenation is switched off, as in the hero test, so that the result is the same on every browser.
              await large.page.addStyleTag({ content: "* { hyphens: manual !important; }" });
              await openFolds(large.page, false);
              const m = await large.page.evaluate(() => {
                const root = document.querySelector<HTMLElement>(".app-page")!;
                const screen = document.documentElement.clientWidth;
                const list = document.querySelector<HTMLElement>(".app-row-body .app-info")!;
                const edge = list.getBoundingClientRect().right;
                const inkRight = (el: HTMLElement) => {
                  const range = document.createRange();
                  range.selectNodeContents(el);
                  return Math.max(...[...range.getClientRects()].map((r) => r.right));
                };
                // The worst label and the worst value: how far its box, and how far its text, ends past the list.
                const worst = {
                  label: { box: 0, ink: 0, text: "" },
                  value: { box: 0, ink: 0, text: "" },
                };
                const cells = [...list.querySelectorAll<HTMLElement>("dt, dd")];
                for (const el of cells) {
                  const w = worst[el.tagName === "DT" ? "label" : "value"];
                  w.box = Math.max(w.box, el.getBoundingClientRect().right - edge);
                  const ink = inkRight(el) - edge;
                  if (ink > w.ink) {
                    w.ink = ink;
                    w.text = (el.textContent ?? "").trim();
                  }
                }
                // A package file name in its parts: after each slash and before its extension. A part drawn
                // on two lines is cut; it is allowed to be when it is wider than the line it is on.
                const cutParts: { name: string; part: string; natural: number; room: number }[] =
                  [];
                let wide = 0;
                let copied = "";
                for (const a of list.querySelectorAll<HTMLElement>("a.mono")) {
                  const nodes: Text[] = [];
                  const walker = document.createTreeWalker(a, NodeFilter.SHOW_TEXT);
                  for (let n = walker.nextNode(); n; n = walker.nextNode()) nodes.push(n as Text);
                  const name = nodes.map((n) => n.data).join("");
                  const room = a.closest("dd")!.clientWidth;
                  let at = 0;
                  // The same break places as `pathParts` in AppPage.vue: the two expressions must stay equal.
                  for (const part of name.split(/(?<=\/)|(?=\.toml$)/)) {
                    const first = at;
                    const last = at + part.length;
                    at = last;
                    let sn: Text | undefined;
                    let so = 0;
                    let en: Text | undefined;
                    let eo = 0;
                    let seen = 0;
                    for (const n of nodes) {
                      if (!sn && first < seen + n.data.length) {
                        sn = n;
                        so = first - seen;
                      }
                      if (!en && last <= seen + n.data.length) {
                        en = n;
                        eo = last - seen;
                      }
                      seen += n.data.length;
                    }
                    if (!sn || !en) continue;
                    const range = document.createRange();
                    range.setStart(sn, so);
                    range.setEnd(en, eo);
                    const tops = [...range.getClientRects()]
                      .filter((r) => r.width > 0)
                      .map((r) => r.top);
                    if (tops.length < 2 || Math.max(...tops) - Math.min(...tops) <= 3) continue;
                    const probe = document.createElement("span");
                    probe.style.cssText = "position:absolute;visibility:hidden;white-space:nowrap";
                    probe.textContent = part;
                    a.appendChild(probe);
                    const natural = probe.getBoundingClientRect().width;
                    probe.remove();
                    if (natural > room - 0.5) wide++;
                    else cutParts.push({ name, part, natural: Math.round(natural), room });
                  }
                }
                // What a visitor copies from a package's file name: the name, and no character the break
                // places added. Only a marketplace page has such a link (a built-in app's link goes to its
                // module's folder), so this runs on the pages that have one, and the test counts them.
                const file = list.querySelector<HTMLAnchorElement>('a.mono[href$=".toml"]');
                if (file) {
                  const selection = window.getSelection()!;
                  selection.selectAllChildren(file);
                  copied = `${selection.toString()}|${file.href}`;
                  selection.removeAllRanges();
                }
                return {
                  values: list.querySelectorAll("dd").length,
                  worst,
                  cutParts,
                  wide,
                  copied,
                  page: root.scrollWidth - root.clientWidth,
                  pageEnd: root.scrollWidth - screen,
                };
              });
              measured++;
              values += m.values;
              wideParts += m.wide;
              const where = `${width}px with ${(16 * percent) / 100}px text, ${path}`;
              if (m.page > 0)
                offenders.push(`${where}: the page's content scrolls sideways by ${m.page}px`);
              if (m.pageEnd > 0)
                offenders.push(`${where}: the content ends ${m.pageEnd}px past the screen`);
              for (const kind of ["label", "value"] as const) {
                const w = m.worst[kind];
                if (w.box > 0.5)
                  offenders.push(
                    `${where}: the box of a ${kind} ends ${Math.round(w.box)}px past the list`,
                  );
                if (w.ink > 0.5)
                  offenders.push(
                    `${where}: the ${kind} "${w.text}" ends ${Math.round(w.ink)}px past the list`,
                  );
              }
              for (const c of m.cutParts)
                offenders.push(
                  `${where}: the part "${c.part}" of the file name "${c.name}" is drawn on two lines (${c.natural}px in a line of ${c.room}px)`,
                );
              if (m.copied) {
                copyChecks++;
                const [text, href] = m.copied.split("|");
                if (!text || !href!.endsWith(`/${text}`))
                  offenders.push(
                    `${where}: a copied file name is "${text}", not the end of ${href}`,
                  );
              }
            }
          } finally {
            await large.context.close();
          }
        }
      }
      expect(offenders, "labels, values or content that leave their card or the screen").toEqual(
        [],
      );
      // At 200 percent: 6 pages at three widths, the 18 pages of the hero test at 320 px (three of them are
      // among the 6) and the 2 label pages; at 150 percent: the 6 pages at three widths.
      expect(measured, "pages measured").toBe(6 * 3 + 15 + 2 + 6 * 3);
      expect(values, "values of the list measured").toBeGreaterThan(300);
      expect(
        wideParts,
        "parts of a file name wider than the line at 200 percent (they break inside)",
      ).toBeGreaterThan(0);
      // The copied name was read on the loads of a page that has a package file link: 20 of the 23 pages
      // at 200 percent on 320 px (not Connectors, which is built in, and not the two label pages, which
      // are CRM, built in), the 6 long-name pages at 360 and 390 px, and the 6 at 150 percent at three
      // widths: 20 + 12 + 18 = 50. The floor is 45, so that a page or two may leave the lists or become
      // built in, and a selector that matches nothing (0) is far below it.
      expect(
        copyChecks,
        "page loads where the copied file name was checked",
      ).toBeGreaterThanOrEqual(45);
    });
  });

  test("the app hero keeps its size on a phone and stacks at a very large text size", async ({
    page,
    browser,
  }) => {
    // 390 and 375 (and 360) are the phones that matter: the 96 px icon with the name under it, at
    // 2.25rem (36 px; a little less where the screen is narrower than 375 px).
    for (const width of [390, 375, 360]) {
      await page.setViewportSize({ width, height: 812 });
      await page.goto(`${base()}/apps/invoicing/`);
      const hero = await page.evaluate(() => {
        const icon = document.querySelector(".app-hero .app-icon")!.getBoundingClientRect();
        const text = document.querySelector(".app-hero-text")!.getBoundingClientRect();
        const pill = document.querySelector(".app-primary")!.getBoundingClientRect();
        return {
          icon: [icon.width, icon.height],
          h1: parseFloat(getComputedStyle(document.querySelector(".app-hero h1")!).fontSize),
          radius: getComputedStyle(document.querySelector(".app-hero .app-icon")!)
            .borderTopLeftRadius,
          // The name has the whole column: the icon is above it, not beside it.
          textBelowIcon: text.top >= icon.bottom - 0.5,
          textWidth: text.width,
          pillOnFirstScreen: pill.bottom <= window.innerHeight,
        };
      });
      expect(hero.icon, `icon at ${width}px`).toEqual([96, 96]);
      expect(hero.h1, `name at ${width}px`).toBeGreaterThanOrEqual(width >= 375 ? 36 : 34);
      expect(hero.radius).toBe("22.37%"); // the squircle
      expect(hero.textBelowIcon, `the name is under the icon at ${width}px`).toBe(true);
      expect(hero.textWidth, `the name has the column at ${width}px`).toBeGreaterThan(width - 40);
      expect(hero.pillOnFirstScreen, `the button is on the first screen at ${width}px`).toBe(true);
    }
    await page.setViewportSize({ width: 320, height: 700 });
    await page.goto(`${base()}/apps/invoicing/`);
    expect((await page.locator(".app-hero .app-icon").boundingBox())!.width).toBe(72);

    // A large default text size (a browser setting: rem and rem media queries scale) must not push
    // the button off the screen or break the name in the middle of a word.
    for (const [width, font] of [
      [390, 32],
      [390, 28],
      [360, 28],
      [414, 32],
      [320, 32],
    ] as const) {
      const context = await browser.newContext({ viewport: { width, height: 844 } });
      const p = await context.newPage();
      const cdp = await context.newCDPSession(p);
      await cdp.send("Page.setFontSizes", { fontSizes: { standard: font, fixed: 13 } });
      // At 200 percent every language's long words are tried, on pages with long labels and values.
      const paths = [
        "/apps/accounting/",
        "/apps/helpdesk/",
        // The names that broke in the middle of a word at 150 and 200 percent text on a 320 px phone.
        "/apps/manufacturing/",
        "/apps/appointments/",
        "/apps/subscriptions/",
        "/apps/connectors/",
        "/apps/dashboards/",
        "/apps/documents/",
        "/apps/ecommerce/",
        "/apps/knowledge/",
        // The narrowest screen at 200 percent: the folds ("Technische Details anzeigen") and the icon
        // labels of the languages with the longest words must wrap inside their pills, not leave the screen.
        ...(font === 32 && width === 320
          ? [
              "/de/apps/accounting/",
              "/fr/apps/accounting/",
              "/pl/apps/accounting/",
              "/fi/apps/email-marketing/",
              "/fi/apps/website/",
              "/pl/apps/projects/",
              "/pl/apps/hr/",
            ]
          : []),
        ...(font === 32 && width === 390
          ? (Object.keys(messages) as (keyof typeof messages)[]).flatMap((l) =>
              ["field-service", "manufacturing", "hr"].map(
                (a) => `${l === "en" ? "" : `/${l}`}/apps/${a}/`,
              ),
            )
          : ["/de/apps/field-service/"]),
      ];
      for (const path of paths) {
        await p.goto(`${base()}${path}`);
        // Hyphenation is switched off, so that the result is the same on every browser.
        await p.addStyleTag({ content: "* { hyphens: manual !important; }" });
        const over = await p.evaluate(() => {
          // The page's own content (the shared header has its own limits at such sizes).
          const root = document.querySelector(".app-page") as HTMLElement;
          const screen = document.documentElement.clientWidth;
          // A missing button or name is a failed test with a message, not a script error.
          const pillEl = document.querySelector(".app-primary");
          const h1 = document.querySelector(".app-hero h1");
          if (!pillEl || !h1) return null;
          const pill = pillEl.getBoundingClientRect();
          const range = document.createRange();
          range.selectNodeContents(h1);
          const lines = new Set([...range.getClientRects()].map((r) => Math.round(r.top))).size;
          return {
            page: root.scrollWidth - root.clientWidth,
            pillEnd: Math.round(pill.right) - screen,
            // Every fold and button of the page: "Show technical details" wraps inside its pill.
            folds: [...document.querySelectorAll("main summary, main .app-pill")]
              .filter((e) => e.getBoundingClientRect().right > screen + 0.5)
              .map((e) => (e.textContent ?? "").trim().slice(0, 30)),
            pageEnd: root.scrollWidth - screen,
            words: (h1.textContent ?? "").trim().split(/\s+/).length,
            lines,
          };
        });
        const where = `${path} at ${width}px with ${font}px text`;
        if (!over) throw new Error(`${where}: no hero name (h1) or no primary button`);
        expect(over.page, `${where}: the page's content scrolls sideways`).toBeLessThanOrEqual(0);
        expect(over.pageEnd, `${where}: the content runs past the screen`).toBeLessThanOrEqual(0);
        expect(over.pillEnd, `${where}: the button leaves the screen`).toBeLessThanOrEqual(0);
        expect(over.folds, `${where}: a fold or pill leaves the screen`).toEqual([]);
        // The name is never cut inside a word that fits the column: at 320 px and 200 percent too
        // (the name shrinks with the room it has), and for the eight names that once broke there.
        // Only a word wider than the column even at the smallest size (one the name may have) breaks.
        const { cut } = await brokenWords(p, ".app-hero h1", true);
        expect(cut, `${where}: the name breaks inside a word that fits`).toEqual([]);
        if (path === "/apps/accounting/")
          expect(over.lines, `${where}: the name breaks inside the word`).toBe(over.words);
      }
      await context.close();
    }
  });

  test("a long page name carries the seams of its compound, keeps its size, and is still the plain name to a reader", async ({
    page,
    request,
  }) => {
    // The index had soft hyphens at the seams of these names; the page's own name did not, so at 150
    // and 200 percent text on a phone it was cut inside a word ("Sähköpostimarkkinoin" / "ti", "E-" /
    // "postmarkn" / "adsföring") and set smaller than the section headings could follow.
    await page.setViewportSize({ width: 320, height: 800 });
    for (const [path, name] of [
      ["/de/apps/invoicing/", "Rechnungsstellung"],
      ["/fi/apps/email-marketing/", "Sähköpostimarkkinointi"],
      ["/fi/apps/inventory/", "Varastonhallinta"],
      ["/sv/apps/email-marketing/", "E-postmarknadsföring"],
      ["/sv/apps/dashboards/", "Instrumentpaneler"],
    ] as const) {
      await page.goto(`${base()}${path}`);
      const h1 = page.locator(".app-hero h1");
      const text = (await h1.textContent())!;
      expect(text, `${path}: soft hyphens at the seams`).toContain("\u00ad");
      expect(text.replaceAll("\u00ad", ""), `${path}: nothing but soft hyphens added`).toBe(name);
      // The name is not set smaller on a phone: it is the same size as any other page's.
      expect(
        parseFloat(await h1.evaluate((el) => getComputedStyle(el).fontSize)),
        `${path}: the name's size`,
      ).toBeGreaterThanOrEqual(30);
      // The title, the Markdown copy and the search index keep the plain name.
      expect(await page.title(), `${path}: title`).toContain(name);
      const md = await (await request.get(`${base()}${path.replace(/\/$/, "")}.md`)).text();
      expect(md, `${path}: the Markdown copy`).toContain(`title: "${name}`);
      expect(md, `${path}: the Markdown copy has no soft hyphen`).not.toContain("\u00ad");
    }
  });

  test("every text on the apps pages keeps 4.5:1 or better, in both colour schemes and when hovered", async ({
    page,
  }) => {
    const pages = [
      "/apps/",
      "/apps/helpdesk/",
      "/apps/accounting/",
      "/apps/connectors/",
      "/de/apps/helpdesk/",
      "/fi/apps/",
    ];
    // The controls whose colours change on hover: the folds, the two pills, the "Read more" fold and
    // the two rows.
    const hover = [
      ".app-more > summary",
      ".app-dev > summary",
      ".app-row > summary",
      ".app-read > summary",
      ".app-primary",
      ".app-getbox .app-pill",
    ];
    let walked = 0;
    for (const scheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme: scheme });
      for (const path of pages) {
        await page.goto(`${base()}${path}`);
        const all = (await contrast(page, null))!;
        walked += all.texts;
        // The page has real text to measure, so a walk that finds nothing cannot pass.
        expect(all.texts, `${scheme} ${path} text nodes`).toBeGreaterThan(20);
        expect(
          all.worst[0]!.ratio,
          `${scheme} ${path} lowest: ${JSON.stringify(all.worst)}`,
        ).toBeGreaterThanOrEqual(4.5);
        await page.reload();
        for (const sel of hover) {
          if (!(await page.locator(sel).count())) continue;
          const rest = (await contrast(page, sel))!;
          expect(rest.worst[0]!.ratio, `${scheme} ${path} ${sel}`).toBeGreaterThanOrEqual(4.5);
          await page.locator(sel).first().hover();
          await page.waitForTimeout(250);
          const hovered = (await contrast(page, sel))!;
          expect(
            hovered.worst[0]!.ratio,
            `${scheme} ${path} ${sel} hovered`,
          ).toBeGreaterThanOrEqual(4.5);
          await page.mouse.move(0, 0);
        }
      }
    }
    expect(walked).toBeGreaterThan(2000);
  });

  test("the contrast walk finds a pale text that no list of selectors names", async ({ page }) => {
    await page.goto(`${base()}/apps/helpdesk/`);
    const before = (await contrast(page, null))!;
    expect(before.worst[0]!.ratio).toBeGreaterThanOrEqual(4.5);
    await page.reload();
    // About 1.6:1 on white: the style of "Safe with AI agents" made pale.
    await page.addStyleTag({ content: ".app-safe li { color: #c4c7cf !important; }" });
    const after = (await contrast(page, null))!;
    expect(after.worst[0]!.ratio).toBeLessThan(2);
    expect(after.worst[0]!.at).toContain("li");
  });

  test("the pill buttons keep an edge in forced colours, and a printed page keeps the technical part", async ({
    page,
  }) => {
    await page.emulateMedia({ forcedColors: "active" });
    // Every pill the apps pages draw: the hero's button, the Get box's button, the folds. The two
    // rows are not pills (the summary of "For developers" was one): their edge is the box they share.
    for (const [path, selectors] of [
      [
        "/apps/accounting/",
        [".app-primary", ".app-getbox .app-pill", ".app-more > summary", ".app-rows"],
      ],
      ["/apps/connectors/", [".app-read > summary", ".app-primary"]],
    ] as const) {
      await page.goto(`${base()}${path}`);
      for (const sel of selectors) {
        const border = await page
          .locator(sel)
          .first()
          .evaluate((el) => {
            const cs = getComputedStyle(el);
            return { style: cs.borderTopStyle, width: parseFloat(cs.borderTopWidth) };
          });
        expect(border, `${path} ${sel}`).toEqual({ style: "solid", width: 1 });
      }
    }
    // Printed (at the width of an A4 page): the folds print open and their buttons are not printed
    // (the content they would open is already there), and neither the hero's button nor the copy
    // buttons are printed.
    await page.setViewportSize({ width: 794, height: 1123 });
    await page.goto(`${base()}/apps/accounting/`);
    await page.emulateMedia({ forcedColors: "none", media: "print" });
    await expect(page.locator(".app-primary")).toBeHidden();
    await expect(page.locator("button.copy").first()).toBeHidden();
    await expect(page.locator("details#developers")).toHaveJSProperty("open", false);
    await expect(page.getByRole("heading", { level: 3, name: "Models" })).toBeVisible();
    // The summary of a row is its heading, so it is printed, without its chevron; the buttons of the
    // card folds are not.
    for (const id of ["information", "for-developers"]) {
      await expect(page.locator(`details.app-row > summary > h2#${id}`)).toBeVisible();
      expect(
        await page
          .locator(`details.app-row:has(#${id}) > summary`)
          .evaluate((el) => getComputedStyle(el, "::after").display),
        `the chevron of #${id} in print`,
      ).toBe("none");
    }
    await expect(page.locator(".app-more > summary").first()).toBeHidden();
    // What the closed row and the closed folds hold is printed: the information list and the cards of
    // the two card folds; the command is drawn on the page and so is printed.
    for (const row of await page.locator("details.app-row, .app-more").all())
      await expect(row).toHaveJSProperty("open", false);
    await expect(page.locator(".app-info")).toBeVisible();
    await expect(page.locator(".app-info dd").last()).toBeVisible();
    await expect(page.locator("#can-do ~ .app-more .app-card").first()).toBeVisible();
    await expect(page.locator("#can-do ~ .app-more .app-card").last()).toBeVisible();
    await expect(page.locator("#keeps ~ .app-more .app-card").last()).toBeVisible();
    await expect(page.locator(".app-getbox pre code")).toBeVisible();
    await expect(page.locator(".app-getbox .app-or")).toBeVisible();
    // A built-in app: the line under the facts strip, which says it is included, is printed too.
    await page.goto(`${base()}/apps/invoicing/`);
    await expect(page.locator(".app-info")).toBeVisible();
    await expect(page.locator(".app-included")).toBeVisible();
    await page.goto(`${base()}/apps/connectors/`);
    await expect(page.locator(".app-read > summary")).toBeHidden();
    // The folds still open on screen: the button is only gone from the printed page.
    await page.emulateMedia({ media: "screen" });
    await expect(page.locator(".app-read > summary")).toBeVisible();
  });

  test("a printed app page is as wide as the paper: no table is wider than the sheet, so none is shrunk", async ({
    page,
  }) => {
    // A table wider than A4 (794 px) is scaled down by the browser to about 7 pt; the technical
    // tables must instead share the width of the paper. Measured as the page's own scroll width in
    // print, in the languages with the longest words, on the pages with the widest tables.
    await page.setViewportSize({ width: 794, height: 1123 });
    await page.emulateMedia({ media: "print" });
    for (const path of [
      "/apps/connectors/",
      "/apps/hr/",
      "/apps/ecommerce/",
      "/apps/accounting/",
      "/apps/sign/",
      "/de/apps/ecommerce/",
      "/de/apps/hr/",
      "/de/apps/accounting/",
      "/de/apps/email-marketing/",
    ]) {
      await page.goto(`${base()}${path}`);
      const m = await page.evaluate(() => ({
        page: document.documentElement.scrollWidth,
        paper: window.innerWidth,
        tables: [...document.querySelectorAll("#developers table")].filter(
          (t) => t.getBoundingClientRect().right > window.innerWidth + 0.5,
        ).length,
      }));
      expect(m.page, `${path}: the printed page is wider than the sheet`).toBeLessThanOrEqual(
        m.paper,
      );
      expect(m.tables, `${path}: tables that run past the sheet`).toBe(0);
    }
  });

  test("a printed app page keeps each card, line, information row, list item and table row whole, a heading with what follows it, and the plain words of the tables", async ({
    page,
  }) => {
    // The sheets are cut by the browser's own pagination, which a test cannot see; what the page
    // asks of it is read from the style that applies in print, on the elements that have to stay
    // together. The words of the tables are measured as they are drawn at the width of A4.
    await page.setViewportSize({ width: 794, height: 1123 });
    await page.emulateMedia({ media: "print" });
    await page.goto(`${base()}/apps/crm/`);
    const asked = await page.evaluate(() => {
      const of = (sel: string, prop: "breakInside" | "breakAfter") => {
        const els = [...document.querySelectorAll(sel)];
        return {
          count: els.length,
          values: [...new Set(els.map((e) => getComputedStyle(e)[prop]))],
        };
      };
      return {
        cards: of(".app-card", "breakInside"),
        safe: of(".app-safe li", "breakInside"),
        icons: of(".app-icons li", "breakInside"),
        info: of(".app-info > div", "breakInside"),
        // A row of a technical table: "or payee" once stood alone at the top of a sheet, in an
        // otherwise empty row under the repeated header, after "Bank account of the payer" at the foot of the last.
        rows: of(".app-dev .prose tr", "breakInside"),
        // An item of a list in the part for developers (the caveats under the package text, the
        // permission groups): a sentence is not cut across two sheets.
        items: of(".app-dev .prose li", "breakInside"),
        h2: of(".app-page h2", "breakAfter"),
        h3: of(".app-dev .prose h3", "breakAfter"),
        h4: of(".app-dev .prose h4", "breakAfter"),
        // The description and the "Read group" line of a model, which stay with its table (they were
        // left at the foot of a sheet, with the table on the next), and the lines under "Permission groups".
        underModel: of(".app-dev .prose h4 + p, .app-dev .prose h4 + p + p", "breakAfter"),
        underHeading: of(".app-dev .prose h3 + p, .app-dev .prose h3 + p + p", "breakAfter"),
      };
    });
    for (const [name, r] of Object.entries(asked)) {
      expect(r.count, `${name}: elements measured`).toBeGreaterThan(0);
      expect(r.values, `${name}: how it is allowed to break`).toEqual(["avoid"]);
    }
    // No word of a cell is split ("masked" once printed as "maske / d", the data class "none" as
    // "non / e" and the group "connectors.user" as "connec / tors.us / er"): a code token breaks only
    // after an underscore or a dot, where the page gives it room to, and every part of it stays
    // whole. No word is allowed to be wider than its cell here: a column that shrinks below its word
    // is exactly the defect (the cell is as narrow as the broken word needs). A4 is 794 px wide, and
    // 680 px inside the usual 15 mm margins.
    for (const sheet of [794, 680]) {
      await page.setViewportSize({ width: sheet, height: 1123 });
      for (const path of [
        "/apps/crm/",
        "/apps/connectors/",
        "/apps/hr/",
        "/apps/ecommerce/",
        "/apps/accounting/",
        "/apps/sign/",
        "/de/apps/ecommerce/",
        "/de/apps/hr/",
        "/de/apps/accounting/",
        "/fi/apps/accounting/",
        "/sv/apps/connectors/",
      ]) {
        await page.goto(`${base()}${path}`);
        const { cut } = await brokenWords(
          page,
          ".app-dev .prose th, .app-dev .prose td",
          false,
          "",
          true,
        );
        expect(cut, `${path} on ${sheet}px paper: a word of a table cell is split`).toEqual([]);
      }
    }
  });

  // The sweeps below visit every page of every language at several widths and text sizes, in a
  // browser whose text size is set through the protocol. Their time limit is set for the whole
  // group, not by test.setTimeout in each body: a limit set in the body cannot cover the fixtures,
  // and a slow start of a page (system Chrome, after another sweep) counted against the default 30 s
  // and failed a test that had not begun. The limit is room, not a fix for a slow sweep. The slowest
  // (the facts strip) makes about 2,900 round trips to the browser for its 49 distinct pages: measured
  // alone, it takes 29 s in the bundled Chromium and 36 s in system Chrome (12 ms a round trip), and 44 s
  // in system Chrome while 32 busy loops took every thread of the machine. A review saw 114 s and 282 s
  // in system Chrome once each and the cause was not found; it was not Chrome's speed on these
  // operations (page loads, resizes and range measurements cost the same in both) and it was not
  // the load of the machine, so a slow run is something to look into, not to wait for.
  test.describe("sweeps over every page, language and size", () => {
    test.describe.configure({ timeout: 900_000 });

    test("the apps index keeps its text readable at a large text size on a narrow screen, in every language", async ({
      browser,
    }) => {
      // The browser's own text size is set (rem and rem media queries both scale; a style rule on the
      // root element would leave the media queries at 16 px). The icon of a tile or a row grows with
      // the text, so beside it the text column would shrink to a few letters per line: from a text
      // column of less than 8rem the text must drop under the icon instead. A word that fits its
      // column is never cut; only a word wider than the column may be, and the words that are, at
      // each size, are listed here: nothing else may be on the list (an ordinary name such as English
      // "Connectors" once broke after "Connecto" at 200 percent on 320 px). The five long compound names
      // (German "Rechnungsstellung", Finnish "Sähköpostimarkkinointi", Swedish "E-postmarknadsföring" and
      // the rest) are not on it: they have seams (softname.ts), a soft hyphen at the joints of the
      // compound, so a line that is too short for one breaks it there and the browser never cuts it
      // inside a word; they were on this list, three of them at 125 percent text on a 375 px phone.
      // The last word on it was in a Finnish tagline, which was reworded on 2026-12-24.
      const indexes = Object.keys(messages).map((l) => (l === "en" ? "/apps/" : `/${l}/apps/`));
      const widest: Record<string, string[]> = {
        "640@200": [],
        "700@200": [],
        "390@150": [],
        "390@200": [],
        "375@200": [],
        "375@125": [],
        "360@175": [],
        "320@150": [],
        "320@200": [],
      };
      for (const [width, percent] of [
        [640, 200],
        [700, 200],
        [390, 150],
        [390, 200],
        [375, 200],
        [375, 125],
        [360, 175],
        [320, 150],
        [320, 200],
      ] as const) {
        const { page, context } = await pageWithTextSize(browser, percent, { width, height: 900 });
        try {
          for (const path of indexes) {
            await page.goto(`${base()}${path}`);
            // Hyphenation is switched off, so that the result is the same on every browser.
            await page.addStyleTag({ content: "* { hyphens: manual !important; }" });
            const where = `${path} at ${width}px with ${percent}% text`;
            const m = await page.evaluate(() => {
              const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
              // The page's own content (the shared header has its own limits at such sizes).
              const store = document.querySelector(".store") as HTMLElement;
              const squeezed: string[] = [];
              const items = [...document.querySelectorAll(".store-tile, .store-row")];
              for (const item of items) {
                const icon = item.querySelector(".app-icon")!.getBoundingClientRect();
                const text = item.querySelector(".store-text")!.getBoundingClientRect();
                if (text.top < icon.bottom - 0.5 && text.width < 7.9 * rem)
                  squeezed.push(
                    `${item.querySelector(".store-name")!.textContent} (${(text.width / rem).toFixed(1)}rem)`,
                  );
              }
              return {
                page: store.scrollWidth - store.clientWidth,
                clipped: [...document.querySelectorAll(".store-text")].filter(
                  (e) => e.scrollWidth > e.clientWidth + 1,
                ).length,
                items: items.length,
                squeezed,
              };
            });
            expect(m, where).toEqual({ page: 0, clipped: 0, items: 30, squeezed: [] });
            const names = await brokenWords(page, ".store-name, .store-tag", true);
            expect(names.cut, `${where}: a word that fits its column is cut`).toEqual([]);
            expect(
              names.wideWords.filter((w) => !widest[`${width}@${percent}`]!.includes(w)),
              `${where}: words wider than their column that are not on the list`,
            ).toEqual([]);
            // The headings shrink with the room they have, so none of their words is cut at all.
            const headings = await brokenWords(
              page,
              ".store-head h1, .store-sec > h2, .store-group h3",
            );
            expect(headings.cut, `${where}: a heading is cut in the middle of a word`).toEqual([]);
          }
        } finally {
          await context.close();
        }
      }
    });

    test("at the normal text size the text of a tile or a row sits beside its icon on every phone and tablet, and no name is cut", async ({
      page,
    }) => {
      // The tile's text drops under the icon only when the column beside it would be narrower than
      // 8rem (128 px), so at 16 px text it does so at no width: the three-column grid at its
      // narrowest (888 to 912 px, a 272 px column) once left 152 px beside the icon and flipped.
      // From 64rem a tile is a column on purpose (icon above text), so it is left out there.
      for (const width of [
        320, 360, 375, 414, 600, 640, 700, 768, 800, 888, 896, 904, 912, 960, 1000,
      ]) {
        await page.setViewportSize({ width, height: 900 });
        await page.goto(`${base()}/apps/`);
        const stacked = await page.evaluate(() =>
          [...document.querySelectorAll(".store-tile, .store-row")]
            .filter((item) => {
              const icon = item.querySelector(".app-icon")!.getBoundingClientRect();
              const text = item.querySelector(".store-text")!.getBoundingClientRect();
              return text.top >= icon.bottom - 0.5;
            })
            .map((item) => item.querySelector(".store-name")!.textContent),
        );
        expect(
          stacked,
          `/apps/ at ${width}px: text under its icon at the normal text size`,
        ).toEqual([]);
      }
      // The narrowest phone: the longest name of each language (German "Rechnungsstellung" in a tile,
      // Finnish "Sähköpostimarkkinointi" in a row) is whole, in every language, at 320 and 360 px.
      for (const width of [320, 360]) {
        await page.setViewportSize({ width, height: 900 });
        for (const locale of Object.keys(messages)) {
          await page.goto(`${base()}${locale === "en" ? "" : `/${locale}`}/apps/`);
          await page.addStyleTag({ content: "* { hyphens: manual !important; }" });
          const { cut } = await brokenWords(page, ".store-name, .store-tag");
          expect(cut, `${locale} index at ${width}px`).toEqual([]);
        }
      }
    });

    test("the index names hyphenate in the languages that make long compounds, and stay whole in English", async ({
      page,
    }) => {
      for (const locale of Object.keys(messages)) {
        await page.goto(`${base()}${locale === "en" ? "" : `/${locale}`}/apps/`);
        const hyphens = await page.evaluate(() => [
          ...new Set(
            [...document.querySelectorAll(".store-name, .store-tag")].map(
              (e) => getComputedStyle(e).hyphens,
            ),
          ),
        ]);
        expect(hyphens, locale).toEqual(
          ["de", "fi", "pl", "sv"].includes(locale) ? ["auto"] : ["manual"],
        );
      }
    });

    test("the trial button stays consistent across app pages, the fold has room and chevrons mirror", async ({
      page,
    }) => {
      const header = () =>
        page.locator(".head-cta .btn.primary").evaluate((el) => {
          const cs = getComputedStyle(el);
          return { background: cs.backgroundColor, color: cs.color, border: cs.borderTopColor };
        });
      await page.goto(`${base()}/apps/`);
      const onIndex = await header();
      await page.goto(`${base()}/apps/helpdesk/`);
      const onApp = await header();
      await page.goto(`${base()}/`);
      const onHome = await header();
      expect(onIndex, "the header button on /apps/ and on an app page").toEqual(onApp);
      expect(onIndex, "the header button on /apps/ and on the home page").toEqual(onHome);

      // The fold under a long purpose does not touch the sentence above it.
      for (const width of [375, 1280]) {
        await page.setViewportSize({ width, height: 900 });
        await page.goto(`${base()}/apps/connectors/`);
        // From the paragraph right above the fold (the caveat of the page), whatever it is.
        const gap = await page.evaluate(
          () =>
            document.querySelector(".app-read > summary")!.getBoundingClientRect().top -
            document.querySelector(".app-read")!.previousElementSibling!.getBoundingClientRect()
              .bottom,
        );
        expect(gap, `space above "Read more" at ${width}px`).toBeGreaterThanOrEqual(12);
      }

      // Right-to-left is not offered, but the back and row chevrons already point the other way.
      for (const [path, chevron] of [
        ["/apps/crm/", ".app-back svg"],
        ["/apps/", ".store-chev svg"],
      ] as const) {
        await page.goto(`${base()}${path}`);
        // The built style sheet turns :dir(rtl) into the list of right-to-left languages (:lang(ar),
        // ...), for browsers that lack :dir(), so a right-to-left page is one with both set.
        const turn = (dir: string, lang: string) =>
          page.evaluate(
            ([d, l, sel]) => {
              document.documentElement.dir = d!;
              document.documentElement.lang = l!;
              return getComputedStyle(document.querySelector(sel!)!).transform;
            },
            [dir, lang, chevron],
          );
        expect(await turn("ltr", "en"), `${path} chevron, left to right`).toBe("none");
        expect(await turn("rtl", "ar"), `${path} chevron, right to left`).toBe(
          "matrix(-1, 0, 0, 1, 0, 0)",
        );
      }
    });

    test("no horizontal scroll at 390px and 320px", async ({ page }) => {
      for (const w of [390, 320]) {
        await page.setViewportSize({ width: w, height: 800 });
        for (const path of [
          "/",
          "/apps/",
          "/docs/agents/mcp/",
          "/apps/helpdesk/",
          "/apps/invoicing/",
          "/de/apps/connectors/",
        ]) {
          await page.goto(`${base()}${path}`);
          const overflow = await page.evaluate(
            () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
          );
          expect(overflow, `${path} at ${w}px`).toBeLessThanOrEqual(0);
          // Once more with every row and fold of an app page open, the technical part too: what is
          // one tap away (the information list in its row, the folded cards, the command, the
          // tables) does not make the page scroll sideways either.
          if (!path.includes("/apps/") || path.endsWith("/apps/")) continue;
          expect(await openFolds(page), `${path}: folds to open`).toBeGreaterThan(1);
          const open = await page.evaluate(
            () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
          );
          expect(open, `${path} at ${w}px with its rows and folds open`).toBeLessThanOrEqual(0);
        }
      }
    });

    test("no name or label is cut in the middle of a word on a phone, in any language", async ({
      page,
      request,
    }) => {
      // The hero's name, the icon names and the information labels (the facts strip and the cards have
      // tests of their own below: this one cannot see a box that grows past its cell).
      let checked = 0;
      for (const locale of Object.keys(messages)) {
        const urls = (await pagesOf(request, locale)).filter((u) => /\/apps\/.+\/$/.test(u));
        expect(urls.length, `${locale} app pages`).toBe(30);
        for (const url of urls) {
          await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
          // The information labels are in a closed row: it is opened, or they have no box to measure
          // (an element without a box is 0 wide and 0 across, and would pass).
          expect(await openFolds(page, false), `${url}: the row to open`).toBeGreaterThan(0);
          // The safety nets (break-word, hyphens) are switched off: a word that does not fit its box
          // then shows as overflow, instead of being broken in the middle by the browser.
          await page.addStyleTag({
            content:
              "* { overflow-wrap: normal !important; hyphens: manual !important; word-break: normal !important; }",
          });
          for (const width of [320, 375, 768]) {
            await page.setViewportSize({ width, height: 800 });
            await settle(page);
            const cut = await page.evaluate(() =>
              [...document.querySelectorAll(".app-hero h1, .app-icons a, .app-info dt")]
                .filter((e) => e.scrollWidth > e.clientWidth + 1)
                .map((e) => `${e.tagName} "${(e.textContent ?? "").trim().slice(0, 30)}"`),
            );
            expect(cut, `${url} at ${width}px`).toEqual([]);
            // Every information label was measured with a box of its own.
            expect(
              await page.evaluate(() =>
                [...document.querySelectorAll(".app-info dt")].every((e) => e.clientWidth > 0),
              ),
              `${url} at ${width}px: the information labels are drawn`,
            ).toBe(true);
          }
          checked++;
        }
      }
      expect(checked).toBe(7 * 30);
    });

    test("at any text size the page name is larger than every section heading, and no card title, technical heading, tagline or large sentence is larger than what it sits under", async ({
      browser,
    }) => {
      // At 150 percent text the section headings were larger than the page name (the heading's size
      // shrank less with the room than the name's did), and at 200 percent on 320 px the large sentence
      // was too. The headings and the sentence are now sizes derived from the name, so this holds at
      // every text size and width, on the index and on app pages (long names included).
      const pages = [
        "/apps/",
        "/apps/accounting/",
        "/apps/crm/",
        "/de/apps/invoicing/",
        "/fi/apps/email-marketing/",
        "/sv/apps/dashboards/",
      ];
      let measured = 0;
      for (const percent of [100, 125, 150, 200]) {
        const { page, context } = await pageWithTextSize(browser, percent);
        try {
          for (const width of [320, 375, 390, 768, 1280]) {
            await page.setViewportSize({ width, height: 900 });
            for (const path of pages) {
              await page.goto(`${base()}${path}`, { waitUntil: "domcontentloaded" });
              const size = await page.evaluate(() => {
                const px = (el: Element | null) =>
                  el ? parseFloat(getComputedStyle(el).fontSize) : 0;
                return {
                  name: px(document.querySelector(".app-hero h1, .store-head h1")),
                  headings: [...document.querySelectorAll(".app-page h2, .store-sec > h2")].map(px),
                  lead: px(document.querySelector(".app-purpose, .store-lead")),
                  // The line under the name (the page's own, absent on the index), the titles of the
                  // cards, and the headings of the technical part, which is closed (a closed fold still has
                  // computed sizes).
                  tagline: px(document.querySelector(".app-tagline")),
                  cards: [...document.querySelectorAll(".app-card h3")].map(px),
                  dev3: [...document.querySelectorAll(".app-dev .prose h3")].map(px),
                  dev4: [...document.querySelectorAll(".app-dev .prose h4")].map(px),
                };
              });
              const where = `${path} at ${width}px with ${percent}% text`;
              expect(size.headings.length, `${where}: section headings`).toBeGreaterThan(1);
              expect(
                Math.max(...size.headings),
                `${where}: the largest section heading`,
              ).toBeLessThan(size.name);
              // And visibly so on an app page up to 150 percent text: a long name was set smaller on a
              // phone and was 3 percent larger than the headings (24.3 px against 23.6) at 100 percent.
              if (path !== "/apps/" && percent <= 150)
                expect(
                  size.name,
                  `${where}: the name is clearly larger than the section headings`,
                ).toBeGreaterThanOrEqual(Math.max(...size.headings) * 1.15);
              expect(size.lead, `${where}: the large sentence`).toBeLessThanOrEqual(size.name);
              expect(size.tagline, `${where}: the tagline`).toBeLessThanOrEqual(size.name);
              // A card title is under the heading of its section (it was larger at 125 percent on a 320 px
              // phone, and larger than the name at 200), and so is a heading of the technical part; a
              // heading under that is under it. They are also never below the size of the text.
              const heading = Math.min(...size.headings);
              if (percent === 100) {
                expect(
                  heading,
                  `${where}: a section heading is clearly larger than the large sentence`,
                ).toBeGreaterThanOrEqual(size.lead * 1.1);
                for (const px of size.cards)
                  expect(
                    px,
                    `${where}: a card title is clearly under the section heading`,
                  ).toBeLessThanOrEqual(heading * 0.95);
              }
              for (const px of size.cards) {
                expect(px, `${where}: a card title and the section heading`).toBeLessThanOrEqual(
                  heading + 0.01,
                );
                expect(px, `${where}: a card title and the name`).toBeLessThan(size.name);
              }
              for (const px of size.dev3)
                expect(
                  px,
                  `${where}: a technical heading and the section heading`,
                ).toBeLessThanOrEqual(heading + 0.01);
              for (const px of size.dev4)
                expect(
                  px,
                  `${where}: a technical sub-heading and the heading above it`,
                ).toBeLessThanOrEqual(Math.min(...size.dev3) + 0.01);
              if (path !== "/apps/") {
                expect(size.cards.length, `${where}: card titles measured`).toBeGreaterThan(0);
                expect(size.dev3.length, `${where}: technical headings measured`).toBeGreaterThan(
                  0,
                );
                expect(
                  size.dev4.length,
                  `${where}: technical sub-headings measured`,
                ).toBeGreaterThan(0);
              }
              measured++;
            }
          }
        } finally {
          await context.close();
        }
      }
      expect(measured).toBe(4 * 5 * pages.length);
    });

    test("the install command of a marketplace app keeps a column of its own at a large text size on a phone, and the copy button does not sit on it", async ({
      browser,
    }) => {
      // The button's room was reserved beside the command, in rem: at 200 percent on 320 px the column
      // was 28 px wide and the command broke into single letters (34 lines, a box 1,479 px high).
      for (const [width, percent] of [
        [320, 200],
        [320, 150],
        [320, 125],
        [375, 200],
        [375, 125],
        [390, 100],
        [640, 200],
      ] as const) {
        const { page, context } = await pageWithTextSize(browser, percent, { width, height: 900 });
        try {
          for (const path of [
            "/apps/accounting/",
            "/fi/apps/email-marketing/",
            "/de/apps/field-service/",
          ]) {
            await page.goto(`${base()}${path}`);
            await page.waitForSelector("html.js-ready");
            await page.addStyleTag({ content: "* { hyphens: manual !important; }" });
            const where = `${path} at ${width}px with ${percent}% text`;
            const m = await page.evaluate(() => {
              const code = document.querySelector(".app-getbox pre code")!;
              const range = document.createRange();
              range.selectNodeContents(code);
              const rects = [...range.getClientRects()].filter((r) => r.width > 0);
              const button = document
                .querySelector(".app-getbox button.copy")!
                .getBoundingClientRect();
              return {
                lines: new Set(rects.map((r) => Math.round(r.top))).size,
                onButton: rects.some(
                  (r) =>
                    r.right > button.left &&
                    r.left < button.right &&
                    r.bottom > button.top &&
                    r.top < button.bottom,
                ),
                box: document
                  .querySelector(".app-getbox div[class*='language-']")!
                  .getBoundingClientRect().height,
              };
            });
            expect(m.lines, `${where}: lines of the command`).toBeLessThanOrEqual(8);
            expect(m.onButton, `${where}: the command runs under the copy button`).toBe(false);
            // Not `allowWide`: the command is an inline element, which has no width of its own, so every
            // word looked wider than "its box" and none was ever reported. The box is the line of the
            // block, and a word of up to 12 letters (obop, modules, install-from, most slugs) must fit it.
            const { cut } = await brokenWords(page, ".app-getbox pre code");
            expect(
              cut.filter((c) => c.split(" ")[0]!.length <= 12),
              `${where}: a word of the command is cut`,
            ).toEqual([]);
            const lead = await brokenWords(page, ".app-getbox p", true);
            expect(lead.cut, `${where}: a word of the sentences in the box is cut`).toEqual([]);
          }
        } finally {
          await context.close();
        }
      }
    });

    test("the page name and the section headings keep their words whole at a larger text size, in every language", async ({
      request,
      browser,
    }) => {
      // The browser's own text size is set to 125, 150 and 200 percent (rem units and rem media
      // queries scale), on 320 and 375 px phones, and every heading of every apps page is asked which
      // of its words were drawn on two lines. A heading shrinks with the room it has (a vw term over a
      // low rem floor), so a word that fits stays whole; a word wider than the column even at the
      // smallest size a heading may have cannot be kept whole by any size and breaks at the column's
      // edge. Those words are listed here, and nothing else may be on the list. (Hyphenation is
      // switched off, so that the result is the same on every browser.) The list is empty: the
      // long page names carry the seams of their compound (softname.ts), like the names on the index, so
      // the browser breaks them at a joint, with a hyphen, and never inside a word; they were on this
      // list at 150 and 200 percent text, and the headings are no wider than a column at any size.
      const widest: Record<string, string[]> = {
        "125@320": [],
        "125@375": [],
        "150@375": [],
        "150@320": [],
        "200@375": [],
        "200@320": [],
      };
      const seen: Record<string, Set<string>> = Object.fromEntries(
        Object.keys(widest).map((k) => [k, new Set<string>()]),
      );
      const sizes = new Map<number, Awaited<ReturnType<typeof pageWithTextSize>>>();
      for (const percent of [125, 150, 200])
        sizes.set(percent, await pageWithTextSize(browser, percent));
      let pages = 0;
      try {
        for (const locale of Object.keys(messages)) {
          for (const url of (await pagesOf(request, locale)).filter((u) =>
            /\/apps\/.+\/$/.test(u),
          )) {
            for (const [percent, { page }] of sizes) {
              await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
              await page.addStyleTag({ content: "* { hyphens: manual !important; }" });
              for (const width of [320, 375]) {
                await page.setViewportSize({ width, height: 900 });
                const { cut, wideWords } = await brokenWords(
                  page,
                  ".app-hero h1, .app-page h2",
                  true,
                );
                const where = `${url} at ${width}px with ${percent}% text`;
                expect(cut, `${where}: a heading is cut inside a word that fits`).toEqual([]);
                for (const w of wideWords) seen[`${percent}@${width}`]!.add(w);
              }
            }
            pages++;
          }
        }
        expect(pages).toBe(7 * 30);
        for (const [key, allowed] of Object.entries(widest)) {
          const extra = [...seen[key]!].filter((w) => !allowed.includes(w));
          expect(extra, `${key}: words wider than the column that are not on the list`).toEqual([]);
        }
        // Not vacuous: the measurement can fail. Without its seams the longest name is wider than its
        // column at 200 percent on the narrowest phone, and the test sees it (the page name used to be
        // drawn so).
        const { page: probe } = sizes.get(200)!;
        await probe.setViewportSize({ width: 320, height: 900 });
        await probe.goto(`${base()}/de/apps/invoicing/`, { waitUntil: "domcontentloaded" });
        await probe.addStyleTag({ content: "* { hyphens: manual !important; }" });
        await probe.evaluate(() => {
          const h1 = document.querySelector(".app-hero h1")!;
          h1.textContent = (h1.textContent ?? "").replaceAll("­", "");
        });
        const bare = await brokenWords(probe, ".app-hero h1", true);
        expect(bare.wideWords, "the name without its seams").toEqual(["Rechnungsstellung"]);
      } finally {
        for (const { context } of sizes.values()) await context.close();
      }
    });

    test("the facts strip keeps every word whole and inside its cell, in the layout its room asks for, in every language, as the page is drawn", async ({
      page,
      request,
      browser,
    }) => {
      // Measured with nothing switched off: each word of each label and value is asked how many lines
      // it was drawn on, and where it sits compared with its cell. (The strip once cut "Experimental"
      // into "Experiment" and "al" between 640 and 810 px, and "Eksperymentalny" up to 800 px, while a
      // test that first switched the safety nets off passed: the cell had shrunk below the word, which
      // that state hid. A word that a cell is too small for is not cut when overflow-wrap is break-word:
      // the box grows past its cell, so the words are also asked to lie inside it.) Every maturity word
      // and the "no other apps" line of every language is tried, at the widths where the layout
      // changes, and at larger text sizes set in the browser, as a visitor sets them.
      const widths = [320, 360, 375, 414, 480, 600, 640, 700, 768, 800, 860, 900, 1024, 1280];
      const large = [
        [320, 200],
        [375, 150],
        [640, 200],
        [900, 150],
      ] as const;
      const sizes = new Map<number, Awaited<ReturnType<typeof pageWithTextSize>>>();
      for (const percent of new Set(large.map(([, p]) => p)))
        sizes.set(percent, await pageWithTextSize(browser, percent));

      /** What the strip looks like now: words cut, text outside its cell, sideways scroll, columns. */
      const measure = async (p: import("@playwright/test").Page) => {
        const { cut } = await brokenWords(p, ".app-facts dt, .app-facts dd");
        const layout = await p.evaluate(() => {
          const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
          const outside: string[] = [];
          const cells = [...document.querySelectorAll(".app-facts > div")];
          for (const cell of cells) {
            const box = cell.getBoundingClientRect();
            for (const el of cell.querySelectorAll("dt, dd")) {
              const range = document.createRange();
              range.selectNodeContents(el);
              for (const r of range.getClientRects())
                if (r.width > 0 && (r.left < box.left - 0.5 || r.right > box.right + 0.5))
                  outside.push(
                    `${(el.textContent ?? "").trim()} (${Math.round(r.left)}..${Math.round(r.right)} in ${Math.round(box.left)}..${Math.round(box.right)})`,
                  );
            }
          }
          const root = document.querySelector(".app-page") as HTMLElement;
          return {
            outside,
            cells: cells.length,
            sideways: root.scrollWidth - root.clientWidth,
            columns: new Set(cells.map((c) => Math.round(c.getBoundingClientRect().left))).size,
            room: (document.querySelector(".app-facts-box") as HTMLElement).clientWidth / rem,
          };
        });
        return { cut, ...layout };
      };
      /** The columns the room asks for: one below 17.5rem, two by two, one row of four from 52rem. */
      const columnsFor = (room: number) => (room < 17.5 ? 1 : room < 52 ? 2 : 4);

      try {
        const seenColumns = new Set<number>();
        for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
          const urls = (await pagesOf(request, locale)).filter((u) => /\/apps\/.+\/$/.test(u));
          const seen = new Set<string>();
          const maturities = new Set<string>();
          let standalone = 0;
          for (const url of urls) {
            await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
            const values = await page.locator(".app-facts dd").allTextContents();
            const key = `${values[0]}|${values[2] === messages[locale].apps.store.standalone}`;
            if (seen.has(key)) continue;
            seen.add(key);
            maturities.add(values[0]!);
            if (values[2] === messages[locale].apps.store.standalone) standalone++;
            const check = async (p: import("@playwright/test").Page, where: string) => {
              const r = await measure(p);
              expect(r.cut, `${locale} ${url} ${where}: a word is cut`).toEqual([]);
              expect(r.outside, `${locale} ${url} ${where}: text outside its cell`).toEqual([]);
              expect(
                r.sideways,
                `${locale} ${url} ${where}: the page scrolls sideways`,
              ).toBeLessThanOrEqual(0);
              expect(r.cells, `${locale} ${url} ${where}: four cells`).toBe(4);
              expect(
                r.columns,
                `${locale} ${url} ${where}: columns for ${r.room.toFixed(1)}rem`,
              ).toBe(columnsFor(r.room));
              seenColumns.add(r.columns);
            };
            for (const width of widths) {
              await page.setViewportSize({ width, height: 900 });
              await check(page, `at ${width}px`);
            }
            // A text size of 150 and 200 percent, the browser's own setting: the strip asks for more
            // room and stacks.
            for (const [width, percent] of large) {
              const big = sizes.get(percent)!.page;
              await big.setViewportSize({ width, height: 900 });
              await big.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
              await check(big, `at ${width}px, ${percent}% text`);
            }
          }
          // Not vacuous: every maturity word a page shows in the language (stable for the seven built-in
          // apps, beta and experimental for the bundled packages), and the line for an app that needs
          // no other app, was on a page that was measured.
          expect([...maturities].sort(), `${locale} maturity words measured`).toEqual(
            Object.values(messages[locale].apps.meta.maturities).sort(),
          );
          expect(standalone, `${locale} pages with no other app measured`).toBeGreaterThan(0);
        }
        // Every layout the strip has was seen: one column, two by two and one row of four.
        expect([...seenColumns].sort(), "strip layouts measured").toEqual([1, 2, 4]);
      } finally {
        for (const { context } of sizes.values()) await context.close();
      }
    });

    test("the cards keep every word that fits whole, and nothing leaves its card", async ({
      page,
      request,
    }) => {
      // The limit, stated: a word wider than its card cannot be kept whole by any rule, so it breaks
      // at the card's edge; the browser hyphenates it only where it has a dictionary (hyphens: auto),
      // and it is switched off here so that the result is the same on every browser. Every other word
      // stays whole, and no text leaves its card. No label has such a word since the Swedish
      // "Integritetsförhandsgranskning" was reworded (2026-12-24), so the test writes that word into
      // the cards of one page itself and does not wait for a translation to hold one.
      const tooWide = "Integritetsförhandsgranskning";
      const widths = [320, 375, 768, 1024, 1280];
      const open = async (url: string) => {
        await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
        await page.addStyleTag({ content: "* { hyphens: manual !important; }" });
        await page.evaluate(() =>
          document
            .querySelectorAll("main details")
            .forEach((d) => ((d as HTMLDetailsElement).open = true)),
        );
      };
      const leaving = () =>
        page.evaluate(() =>
          [...document.querySelectorAll(".app-card")]
            .filter((c) => c.scrollWidth > c.clientWidth + 1)
            .map((c) => (c.querySelector("h3")?.textContent ?? "").trim().slice(0, 30)),
        );
      let cards = 0;
      for (const locale of ["de", "sv", "fi", "pl"] as const) {
        const urls = (await pagesOf(request, locale)).filter((u) => /\/apps\/.+\/$/.test(u));
        for (const url of urls) {
          await open(url);
          for (const width of widths) {
            await page.setViewportSize({ width, height: 900 });
            const r = await brokenWords(page, ".app-card h3, .app-card-text", true);
            expect(r.cut, `${url} at ${width}px`).toEqual([]);
            expect(await leaving(), `${url} at ${width}px: text leaves its card`).toEqual([]);
            cards += await page.locator(".app-card").count();
          }
        }
      }
      // Not vacuous: there are cards, and the word that is too wide is seen to break in some of them
      // and to leave none.
      expect(cards).toBeGreaterThan(1000);
      await open("/sv/apps/connectors/");
      await page.evaluate(
        (word) =>
          document.querySelectorAll(".app-card h3").forEach((h) => {
            h.textContent = word;
          }),
        tooWide,
      );
      let wide = 0;
      for (const width of widths) {
        await page.setViewportSize({ width, height: 900 });
        const r = await brokenWords(page, ".app-card h3", true);
        expect(r.cut, `${tooWide} at ${width}px`).toEqual([]);
        expect(await leaving(), `${tooWide} at ${width}px: leaves its card`).toEqual([]);
        wide += r.wide;
      }
      expect(wide, "words wider than their card, which the test allows to break").toBeGreaterThan(
        0,
      );
    });

    test("the AI list, the card titles and the card text keep every word that fits whole at a large text size on a phone", async ({
      browser,
      request,
    }) => {
      // The lines about AI agents sat beside an icon, and the box round them was in rem: at 200
      // percent text on a 320 px phone the line had 158 of the box's 256 px, and English words that fit
      // the box ("placeholders", "permissions") were cut inside. A card
      // title ("statement") was cut the same way. Hyphenation is switched off (English has none anyway,
      // so what is measured is what a visitor sees), every fold is open, and a word wider than the
      // whole line may still break: nothing can keep it whole.
      let items = 0;
      let wide = 0;
      for (const [width, percent] of [
        [320, 200],
        [375, 200],
        [320, 150],
        [320, 125],
      ] as const) {
        const { page, context } = await pageWithTextSize(browser, percent, { width, height: 900 });
        try {
          for (const url of (await pagesOf(request, "en")).filter((u) => /\/apps\/.+\/$/.test(u))) {
            await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
            await page.addStyleTag({ content: "* { hyphens: manual !important; }" });
            await page.evaluate(() =>
              document
                .querySelectorAll("main details")
                .forEach((d) => ((d as HTMLDetailsElement).open = true)),
            );
            const r = await brokenWords(page, ".app-safe li, .app-card h3, .app-card-text", true);
            expect(r.cut, `${url} at ${width}px with ${percent}% text`).toEqual([]);
            wide += r.wide;
            items += await page.locator(".app-safe li, .app-card").count();
          }
        } finally {
          await context.close();
        }
      }
      // Not vacuous: there are lines and cards in numbers, and some word really is wider than its line.
      expect(items).toBeGreaterThan(1000);
      expect(wide, "words wider than their line, which the test allows to break").toBeGreaterThan(
        0,
      );
    });

    test("the Markdown copy of every app page says what the page says, in every language", async ({
      page,
      request,
    }) => {
      let checked = 0;
      for (const locale of Object.keys(messages) as (keyof typeof messages)[]) {
        const needsApproval = messages[locale].apps.store.needsApproval;
        const urls = (await pagesOf(request, locale)).filter((u) => /\/apps\/.+\/$/.test(u));
        for (const url of urls) {
          await page.goto(`${base()}${url}`, { waitUntil: "domcontentloaded" });
          const view = await page.evaluate(() => {
            const t = (e: Element | null) => (e?.textContent ?? "").replace(/\s+/g, " ").trim();
            const cards = (heading: string) =>
              [
                ...document.querySelectorAll(
                  `${heading} ~ ul.app-cards > li.app-card, ${heading} ~ .app-more li.app-card`,
                ),
              ].map((c) => ({
                kicker: t(c.querySelector(".app-card-kicker")),
                title: t(c.querySelector(".app-card-title")),
                text: t(c.querySelector(".app-card-text")),
                approval: !!c.querySelector(".app-card-note"),
              }));
            const icons = (section: Element | undefined) =>
              [...(section?.querySelectorAll(".app-icons a") ?? [])].map((a) => ({
                name: t(a),
                href: a.getAttribute("href"),
              }));
            const sections = [...document.querySelectorAll(".app-page > section")];
            return {
              facts: [...document.querySelectorAll(".app-facts > div")].map((d) => ({
                label: t(d.querySelector("dt")),
                value: t(d.querySelector("dd")),
              })),
              actions: cards("#can-do"),
              models: cards("#keeps"),
              safe: [...document.querySelectorAll(".app-safe li")].map((li) => t(li)),
              works: icons(sections.find((s) => s.querySelector("#works-with"))),
              related: icons(
                sections.find(
                  (s) => s.querySelector(".app-icons") && !s.querySelector("#works-with"),
                ),
              ),
              info: [...document.querySelectorAll(".app-info > div")].map((d) => ({
                label: t(d.querySelector("dt")),
                value: t(d.querySelector("dd")),
              })),
              // The caveats under the first heading of the folded part ("What the package does and
              // does not do"): the list items between it and the next heading.
              limits: (() => {
                const out: string[] = [];
                const first = document.querySelector(".app-dev .prose h3");
                for (
                  let el = first?.nextElementSibling ?? null;
                  el && el.tagName !== "H3";
                  el = el.nextElementSibling
                )
                  out.push(...[...el.querySelectorAll("li")].map((li) => t(li)));
                return out;
              })(),
            };
          });
          // A no-break space (French puts one before a semicolon) reads as a space on the page.
          const md = (
            await (await request.get(`${base()}${url.replace(/\/$/, "")}.md`)).text()
          ).replace(/[  ]/g, " ");
          const lines = md.split("\n");
          const where = `${locale} ${url}`;
          // The strip is the first list of the copy, line for line (the Information list repeats some of
          // its labels and values further down, so a line that is merely contained would not do).
          const first = lines.findIndex((l) => l.startsWith("- **"));
          const strip: string[] = [];
          for (let i = first; first >= 0 && lines[i]?.startsWith("- **"); i++)
            strip.push(lines[i]!);
          expect(strip, `${where} facts`).toEqual(
            view.facts.map((f) => `- **${f.label}:** ${f.value}`),
          );
          for (const c of view.actions)
            expect(
              lines.some(
                (l) =>
                  l.startsWith(`- **${c.kicker}: `) &&
                  l.toLowerCase().includes(c.title.toLowerCase()) &&
                  l.endsWith(`: ${c.text}`) &&
                  l.includes(needsApproval) === c.approval,
              ),
              `${where} action ${c.kicker} ${c.title}`,
            ).toBe(true);
          for (const c of view.models)
            expect(lines, `${where} keeps`).toContain(`- **${c.title}**: ${c.text}`);
          for (const line of view.safe) expect(lines, `${where} safe`).toContain(`- ${line}`);
          for (const a of [...view.works, ...view.related])
            expect(md, `${where} link`).toContain(`[${a.name}](${a.href})`);
          // The lists are as long as the page's, not only contained in it.
          const section = (heading: string) => {
            const at = lines.indexOf(heading);
            if (at < 0) return [];
            const list: string[] = [];
            for (let i = at + 2; i < lines.length && lines[i]!.startsWith("- "); i++)
              list.push(lines[i]!);
            return list;
          };
          const listed = (heading: string) => section(heading).length;
          expect(listed(`## ${messages[locale].apps.store.worksWith}`), `${where} works with`).toBe(
            view.works.length,
          );
          expect(listed(`## ${messages[locale].apps.h.related}`), `${where} related`).toBe(
            view.related.length,
          );
          expect(listed(`## ${messages[locale].apps.store.info}`), `${where} information`).toBe(
            view.info.length,
          );
          // The caveats the plain text leaves out are the same list on the page and in the copy, item
          // for item (an app without any has none in both).
          const pkg = lines.indexOf(`### ${messages[locale].apps.h.package}`);
          expect(pkg, `${where} package heading`).toBeGreaterThan(0);
          const next = lines.findIndex((l, i) => i > pkg && l.startsWith("### "));
          expect(
            lines
              .slice(pkg + 1, next)
              .filter((l) => l.startsWith("- "))
              .map((l) => l.slice(2).replace(/\*\*/g, "")),
            `${where} caveats under the package text`,
          ).toEqual(view.limits);
          for (const r of view.info) {
            // The row of the Information section (the strip above repeats some labels).
            const line = section(`## ${messages[locale].apps.store.info}`).find((l) =>
              l.startsWith(`- **${r.label}:**`),
            );
            expect(line, `${where} information ${r.label}`).toBeDefined();
            expect(line, `${where} information ${r.label}`).toContain(r.value);
          }
          checked++;
        }
      }
      expect(checked).toBe(7 * 30);
    });
  });

  test("no VitePress runtime is left in the files that are deployed", async () => {
    // transformHtml takes the framework script out of every page; postbuild takes the files out of
    // the output, so nothing dead is served (the pages load /site/site.js and nothing from here).
    const assets = join(siteDir, "assets");
    expect(readdirSync(assets).filter((f) => f.endsWith(".js"))).toEqual([]);
    expect(existsSync(join(assets, "chunks"))).toBe(false);
  });

  test("pages are usable with the keyboard: skip link first, then the header", async ({ page }) => {
    await page.goto(`${base()}/docs/`);
    await page.keyboard.press("Tab");
    await expect(page.getByRole("link", { name: "Skip to the content" })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/#main$/);
  });
});
