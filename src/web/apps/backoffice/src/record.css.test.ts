// A record's own lines (who goes on, how an order is sent) sit in the gutter of its blocks, on the
// full page too (D15, D16).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
const css = read("./record.css");

it("pads the lines as the blocks, and the full page's gutter rule applies to them", () => {
  const at = css.indexOf("\n.record > .rec-note {");
  const rule = css.slice(at, css.indexOf("}", at));
  expect(at).toBeGreaterThan(0);
  expect(rule).toContain("padding-inline: var(--space-5);");
  expect(rule).not.toContain("margin-inline");
  const full = css.slice(css.indexOf("\n.record.full\n  > :not("));
  expect(full.slice(0, full.indexOf(")"))).not.toContain("rec-note");
  expect(read("./apps/purchase/order-print.css")).not.toContain("margin-inline");
});

it("gives a phone's value the whole width of its box, the name above it (P9)", () => {
  const rule = (selector: string) => {
    const at = css.indexOf(`\n${selector} {`);
    return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
  };
  expect(rule(".record.phone .has-prefix.has-prefix")).toContain("flex-direction: column;");
  expect(rule(".record.phone .has-prefix > .field-prefix")).toContain("max-inline-size: 100%;");
});
