// A product's picture is shown whole, on the gallery and on the till (U141).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const rule = (file: string, selector: string) => {
  const css = readFileSync(new URL(file, import.meta.url), "utf8");
  const at = css.indexOf(`\n${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
};

it("fits the picture into its tile instead of cutting it", () => {
  expect(rule("./kanban.css", ".kcover img")).toContain("object-fit: contain");
  expect(rule("./apps/pos/pos.css", ".pos-tile-img img")).toContain("object-fit: contain");
});
