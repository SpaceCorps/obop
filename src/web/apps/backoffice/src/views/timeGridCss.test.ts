// A block of the week grid shows whole lines only: what does not fit goes into a second column,
// out of sight, instead of being cut through (D5, P5).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const css = readFileSync(new URL("../calendar.css", import.meta.url), "utf8");
const rule = (selector: string) => {
  const at = css.indexOf(`\n${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
};

it("wraps a line that does not fit out of the block", () => {
  expect(rule(".tg-ev")).toContain("flex-flow: column wrap;");
  expect(rule(".tg-ev > :is(.tg-time, .tg-title, .tg-second)")).toContain("flex: none;");
});
