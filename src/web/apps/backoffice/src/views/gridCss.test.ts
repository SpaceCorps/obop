// The hint of a week with nothing in it is centred, its buttons too (D8).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const css = readFileSync(new URL("./grid.css", import.meta.url), "utf8");
const rule = (selector: string) => {
  const at = css.indexOf(`\n${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
};

it("centres the buttons of the empty week with its text", () => {
  expect(rule(".tsgrid-none")).toContain("text-align: center;");
  expect(rule(".tsgrid-none .actionrow")).toContain("justify-content: center;");
});
