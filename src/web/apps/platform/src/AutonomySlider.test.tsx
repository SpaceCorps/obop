// @vitest-environment jsdom
// The words under the autonomy slider say what the level does. They must say the same as the level
// table of docs/DEPLOY.md ("The agent"): at levels 1 and 3 a plain create or update is applied at
// once, and what waits is a commit (post, send, pay, confirm, delete, move a status). "Drafts"
// suggested that nothing is applied (D110, audit SGN14).
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { AutonomySlider } from "./AutonomySlider.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const here = dirname(fileURLToPath(import.meta.url));
const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];
const catalogue = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(resolve(here, "../locales", lang, "messages.json"), "utf8"));

let container: HTMLDivElement;
let root: Root;

/** The label of a level and the sentence under it, as the page shows them. */
async function level(n: number): Promise<{ label: string; body: string }> {
  await act(async () => {
    root.render(<AutonomySlider value={n} onChange={() => {}} />);
  });
  const p = container.querySelector(".autonomy-says")!;
  const label = p.querySelector("strong")?.textContent ?? "";
  return { label, body: (p.textContent ?? "").replace(label, "").trim() };
}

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

describe("the level table of docs/DEPLOY.md", () => {
  const deploy = readFileSync(resolve(here, "../../../../../docs/DEPLOY.md"), "utf8");
  const row = (n: number) => deploy.split("\n").find((l) => l.startsWith(`| ${n} |`)) ?? "";

  it("applies a create or an update at once at levels 1 and 3, and gates the rest", () => {
    expect(row(0)).toMatch(/read and answer/);
    expect(row(1)).toMatch(/create and edit records \(applied at once\)/);
    expect(row(1)).toMatch(/cannot post, send, pay, confirm or delete/);
    expect(row(1)).toMatch(/cannot move a status/);
    expect(row(2)).toMatch(/is stored as a plan/);
    expect(row(3)).toMatch(/draft changes apply at once/);
    expect(row(3)).toMatch(/still a plan/);
  });
});

describe("the words under the slider", () => {
  it("level 1 says edits are applied at once and names what it cannot do", async () => {
    const { label, body } = await level(1);
    expect(label).toBe("Read and draft");
    expect(body).toMatch(/^Creates and edits records at once, without asking\./);
    for (const word of ["post", "send", "pay", "confirm", "delete", "move a status"])
      expect(body, word).toContain(word);
  });

  it("level 3 says edits are applied at once and names what still waits", async () => {
    const { label, body } = await level(3);
    expect(label).toBe("Full");
    expect(body).toMatch(/^Creates and edits records at once, without asking\./);
    for (const word of ["Posting", "sending", "paying", "deleting", "moving a status", "approval"])
      expect(body, word).toContain(word);
  });

  it("levels 0 and 2 say nothing changes, and that every change waits", async () => {
    expect((await level(0)).body).toBe("Reads and answers. It can change nothing.");
    expect((await level(2)).body).toBe("Proposes every change. Each one waits for your approval.");
  });

  it("no level calls an applied edit a draft", async () => {
    for (const n of [0, 1, 2, 3]) expect((await level(n)).body, `level ${n}`).not.toMatch(/draft/i);
  });

  for (const lang of LANGS) {
    it(`${lang}: levels 1 and 3 are translated whole, and the old sentences are gone`, async () => {
      const cat = catalogue(lang);
      provideCatalogue(lang, cat);
      await setLanguage(lang, false);
      for (const n of [1, 3]) {
        const { body } = await level(n);
        expect(body, `${lang} level ${n}`).not.toContain("Creates and edits");
        expect(/[{}]/.test(body), `${lang} level ${n}: ${body}`).toBe(false);
        expect(body.length, `${lang} level ${n}`).toBeGreaterThan(40);
      }
      expect(cat["Also drafts records. Nothing is posted, sent or paid."]).toBeUndefined();
      expect(
        cat["Applies drafts at once. Sending, paying and anything external still wait for you."],
      ).toBeUndefined();
    });
  }
});

// One announcement: the value text carries the label and the sentence, said when the value changes.
// A live region or a description that repeats the same words would be read twice (audit SGN13).
describe("the slider is announced once", () => {
  it("puts the label and the sentence in the value text, with no live region and no description", async () => {
    await level(1);
    const range = container.querySelector<HTMLInputElement>('input[type="range"]')!;
    expect(range.getAttribute("aria-valuetext")).toBe(
      "Read and draft. Creates and edits records at once, without asking. It cannot post, send, pay, confirm, delete or move a status.",
    );
    expect(range.hasAttribute("aria-describedby")).toBe(false);
    expect(container.querySelector("[aria-live]")).toBeNull();
    expect(container.querySelector('[role="status"], [role="alert"]')).toBeNull();
  });

  it("follows the value", async () => {
    for (const [n, label] of [
      [0, "Read only"],
      [2, "Assistant"],
      [3, "Full"],
    ] as const) {
      await level(n);
      const range = container.querySelector<HTMLInputElement>('input[type="range"]')!;
      expect(range.getAttribute("aria-valuetext")).toMatch(new RegExp("^" + label + "\\. "));
    }
  });
});
