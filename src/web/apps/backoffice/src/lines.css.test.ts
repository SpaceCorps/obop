// A line table's heading wraps rather than lose its words in a narrow column (D27).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const css = readFileSync(new URL("./lines.css", import.meta.url), "utf8");

it("lets a heading wrap", () => {
  const at = css.indexOf("\n.lines-table th {");
  const rule = css.slice(at, css.indexOf("}", at));
  expect(at).toBeGreaterThan(0);
  expect(rule).not.toContain("nowrap");
  expect(rule).toContain("vertical-align: bottom;");
  expect(rule).toContain("overflow-wrap: break-word;");
});
