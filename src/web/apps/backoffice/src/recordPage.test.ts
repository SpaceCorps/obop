// On a full record page a boxed panel stands at the form's inset, like the lock banner (U217).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const css = readFileSync(new URL("./record.css", import.meta.url), "utf8");
/** The classes a `.record.full > :not(…)` or `:is(…)` rule names. */
const named = (pseudo: "not" | "is") =>
  (new RegExp(`\\.record\\.full\\s*> :${pseudo}\\(([^)]*)\\)`).exec(css)?.[1] ?? "")
    .split(",")
    .map((s) => s.trim());

it("gives boxes that bring their own margin the page's inset, not a second one", () => {
  // The record's own two notes, and the panels of the apps with a margin of their own.
  const boxes = [
    ".rec-lock",
    ".rec-made",
    ".so-invoice",
    ".inv-ledger",
    ".prj-panel",
    ".sup-receipts",
    ".sup-avail",
    ".sup-onhand",
  ];
  for (const rule of [named("not"), named("is")])
    for (const box of boxes) expect(rule).toContain(box);
});
