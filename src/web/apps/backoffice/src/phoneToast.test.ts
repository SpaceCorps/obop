// On a phone a toast drops below the header of an open record sheet, not over its title (U218).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

it("moves the toasts below a record sheet's header", () => {
  const components = read("../../../packages/ui/src/components.css");
  expect(components).toMatch(
    /@media \(max-width: 48rem\) \{\s*\.toasts \{\s*inset-block: calc\(env\(safe-area-inset-top, 0px\) \+ var\(--toast-top, 3\.75rem\)\) auto;/,
  );
  // The sheet covers the whole phone below 40rem; its header is about 6rem high.
  expect(read("./style.css")).toMatch(
    /@media \(max-width: 40rem\) \{\s*\.canvas:has\(\.record\.sheet\) \{\s*--toast-top: 6\.25rem;/,
  );
});
