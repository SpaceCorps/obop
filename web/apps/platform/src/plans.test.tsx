// @vitest-environment jsdom
// The plan cards of the sign-up app, mounted for real: what they say about instances, the AI
// allowance and billing is what the control plane does (D110, audit SGN3, DOC6, SGN5, SGN13).
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import type { Plan } from "./api.ts";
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
