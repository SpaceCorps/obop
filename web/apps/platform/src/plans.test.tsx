// @vitest-environment jsdom
// The plan cards of the sign-up app, mounted for real: what they say about instances, the AI
// allowance and billing is what the control plane does (D110, audit SGN3, DOC6, SGN5, SGN13).
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import type { Instance, Plan } from "./api.ts";
import { Allowance } from "./App.tsx";
import { PlanPicker } from "./plans.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];
// A path, not a URL object: the page's own `URL` of this test environment is not Node's.
const here = dirname(fileURLToPath(import.meta.url));
const read = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(resolve(here, "../locales", lang, "messages.json"), "utf8"));

/** The three plans as `GET /api/platform/plans` sends them (crates/kernel/obop-platform/src/plans.rs). */
const PLANS: Plan[] = [
  {
    id: "solo",
    name: "Solo",
    price_eur: 19,
    currency: "EUR",
    instances: 1,
    ai_cap_usd: 4,
    approx_tokens: 20_000_000,
    models: ["claude-haiku-5-5"],
    rpm: 30,
  },
  {
    id: "team",
    name: "Team",
    price_eur: 49,
    currency: "EUR",
    instances: 1,
    ai_cap_usd: 12,
    approx_tokens: 65_000_000,
    models: ["claude-haiku-5-5", "claude-sonnet-5-5"],
    rpm: 60,
  },
  {
    id: "business",
    name: "Business",
    price_eur: 129,
    currency: "EUR",
    instances: 3,
    ai_cap_usd: 35,
    approx_tokens: 190_000_000,
    models: ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"],
    rpm: 120,
  },
];

let container: HTMLDivElement;
let root: Root;

async function show(value: "solo" | "team" | "business" = "solo", onChange = () => {}) {
  await act(async () => {
    root.render(<PlanPicker list={PLANS} value={value} onChange={onChange} />);
  });
}

/** The card of a plan: the label that wraps its radio. */
const card = (name: string) =>
  [...container.querySelectorAll<HTMLLabelElement>("label.plan-card")].find(
    (l) => l.querySelector(".plan-name")?.textContent === name,
  )!;
const items = (name: string) =>
  [...card(name).querySelectorAll("li")].map((li) => li.textContent ?? "");

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("what a card says about instances", () => {
  it("says one instance for a plan that holds one", async () => {
    await show();
    expect(items("Solo")[0]).toBe("One instance");
    expect(items("Team")[0]).toBe("One instance");
  });

  it("says up to three, each billed on its own, for the plan that holds three", async () => {
    await show();
    const line = items("Business")[0]!;
    expect(line).toContain("Up to 3 instances");
    expect(line).toContain("billed on its own");
    expect(line).toContain("its own AI allowance");
    // The old line read as three instances for the price.
    expect(card("Business").textContent).not.toContain("Instances: 3");
    expect(card("Business").textContent).not.toMatch(/\b3 instances included\b/);
  });

  for (const lang of LANGS) {
    it(`${lang}: the line is a sentence in the language and carries the number`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      await show();
      const line = items("Business")[0]!;
      expect(line).toContain("3");
      expect(/[{}]/.test(line), line).toBe(false);
      expect(line).not.toContain("Up to 3 instances");
      expect(items("Solo")[0], lang).not.toBe("One instance");
    });
  }
});

// The proxy meters money, so the sign-up app says money. A token count is the allowance at the price
// of one model, true for that model only (audit SGN5).
describe("the AI allowance is shown in dollars, not in tokens", () => {
  it("says the cap per 30 days on every card and that tokens depend on the model", async () => {
    await show();
    expect(items("Solo")[1]).toBe("AI allowance: $4 per 30 days");
    expect(items("Team")[1]).toBe("AI allowance: $12 per 30 days");
    expect(items("Business")[1]).toBe("AI allowance: $35 per 30 days");
    for (const name of ["Solo", "Team", "Business"])
      expect(card(name).textContent, name).not.toMatch(/token|million|Mio/i);
    expect(container.textContent).toContain(
      "How many tokens the allowance buys depends on the model. A stronger model uses it faster.",
    );
  });

  it("de: the amounts follow the language of the page, not the browser's", async () => {
    provideCatalogue("de", read("de"));
    await setLanguage("de", false);
    await show();
    // Intl in German: "19 €" and "4 $", with a no-break space.
    expect(card("Solo").textContent).toMatch(/19\s€/);
    expect(items("Solo")[1]).toMatch(/^KI-Kontingent: 4\s\$ pro 30 Tage$/);
    expect(container.textContent).toContain("hängt vom Modell ab");
  });

  async function meter(use: object) {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify(use), {
            status: 200,
            headers: { "content-type": "application/json" },
          }),
      ),
    );
    await act(async () => {
      root.render(<Allowance token="t" instance={{ id: "i1" } as Instance} />);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    return {
      bar: container.querySelector<HTMLElement>('[role="meter"]'),
      text: container.querySelector(".hint")?.textContent ?? "",
    };
  }

  it("the meter reads spend of cap in dollars", async () => {
    const { bar, text } = await meter({
      spend_usd: 0.37,
      cap_usd: 4,
      approx_tokens_used: 2_055_555,
      approx_tokens_cap: 22_222_222,
      resets_at: null,
    });
    expect(text).toBe("$0.37 of $4 AI allowance used in this 30-day period");
    expect(bar?.getAttribute("aria-valuenow")).toBe("9");
    expect(bar?.getAttribute("aria-valuetext")).toBe(text);
    expect(text).not.toMatch(/token/i);
  });

  it("a spend over the cap is the whole allowance, never more than it", async () => {
    const { bar, text } = await meter({
      spend_usd: 4.2,
      cap_usd: 4,
      approx_tokens_used: 23_333_333,
      approx_tokens_cap: 22_222_222,
      resets_at: null,
    });
    expect(text).toBe("$4 of $4 AI allowance used in this 30-day period");
    expect(bar?.getAttribute("aria-valuenow")).toBe("100");
  });

  it("shows no meter for an instance without a cap", async () => {
    const { bar } = await meter({
      spend_usd: 0,
      cap_usd: 0,
      approx_tokens_used: 0,
      approx_tokens_cap: 0,
      resets_at: null,
    });
    expect(bar).toBeNull();
  });
});

// The plans are a radio group: the browser gives it the arrow keys and tells a screen reader which
// plan is chosen. The chosen card also shows a check mark, so the choice does not rest on colour
// alone (WCAG 1.4.1; audit SGN13).
describe("the plan cards are a radio group a person can use without seeing colour", () => {
  const radios = () => [...container.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
  const name = (r: HTMLElement) =>
    (r.getAttribute("aria-labelledby") ?? "")
      .split(" ")
      .map((id) => document.getElementById(id)?.textContent ?? "")
      .join(" ")
      .trim();
  const described = (r: HTMLElement) =>
    (r.getAttribute("aria-describedby") ?? "")
      .split(" ")
      .map((id) => document.getElementById(id)?.textContent ?? "")
      .join(" ");

  it("is one group of native radios, with exactly one checked", async () => {
    await show("team");
    expect(radios()).toHaveLength(3);
    expect(new Set(radios().map((r) => r.name))).toEqual(new Set(["plan"]));
    const checked = radios().filter((r) => r.checked);
    expect(checked.map((r) => r.value)).toEqual(["team"]);
  });

  it("names each radio by its plan and describes it by price and details", async () => {
    await show("solo");
    expect(radios().map(name)).toEqual(["Solo", "Team", "Business"]);
    const business = described(radios()[2]!);
    expect(business).toContain("€129 a month");
    expect(business).toContain("Up to 3 instances");
    // The name is the plan's alone, not the whole card's text.
    expect(name(radios()[2]!)).not.toContain("instances");
  });

  it("marks the chosen card with a check as well as a colour", async () => {
    await show("business");
    const cards = [...container.querySelectorAll("label.plan-card")];
    expect(cards.map((c) => c.classList.contains("chosen"))).toEqual([false, false, true]);
    for (const c of cards) {
      const mark = c.querySelector(".plan-check");
      expect(mark, "every card has the mark; only the chosen one shows it").not.toBeNull();
      expect(mark!.getAttribute("aria-hidden")).toBe("true");
      expect(mark!.querySelector("svg")).not.toBeNull();
    }
  });

  it("the style sheet shows the mark only on the chosen card and has a forced-colors rule", () => {
    const css = readFileSync(resolve(here, "style.css"), "utf8");
    expect(css).toMatch(/\.plan-check\s*\{[^}]*visibility:\s*hidden/);
    expect(css).toMatch(/\.plan-card\.chosen \.plan-check\s*\{[^}]*visibility:\s*visible/);
    expect(css).toMatch(
      /@media \(forced-colors: active\)[\s\S]*\.plan-card\.chosen[\s\S]*Highlight/,
    );
  });
});
