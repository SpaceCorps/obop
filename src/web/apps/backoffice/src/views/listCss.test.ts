// A yes is not good news by itself ("Low stock: Yes", "Deprecated: Yes"), so it takes the text
// colour, not the success green (U130).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const css = readFileSync(new URL("../list.css", import.meta.url), "utf8");

it("draws a yes in the ordinary text colour", () => {
  const rule = /^\.yes\s*\{([^}]*)\}/m.exec(css)![1]!;
  expect(rule).toMatch(/color:\s*var\(--text\);/);
});

it("keeps no room for the floating button where the bar has New (U120)", () => {
  const rule = /\.main:has\(\.listview > \.list-foot\) \.listview > \.tablewrap\s*\{([^}]*)\}/;
  expect(rule.exec(css)?.[1]).toMatch(/padding-block-end:\s*0;/);
});

it("ends a long badge with dots inside its pill, in a list cell (U073)", () => {
  expect(/^\.list td > \.badge\s*\{([^}]*)\}/m.exec(css)?.[1]).toMatch(/max-inline-size:\s*100%;/);
  expect(/^\.badge-text\s*\{([^}]*)\}/m.exec(css)?.[1]).toMatch(/text-overflow:\s*ellipsis;/);
});
