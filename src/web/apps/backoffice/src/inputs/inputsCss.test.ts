// The room a date field leaves for its button and its zone is for its own input: the calendar sits
// inside the field, and its Time box must not get that padding (U169).
import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const css = readFileSync(new URL("./inputs.css", import.meta.url), "utf8");

it("pads the field's own input only, not the Time box of its calendar", () => {
  expect(css).toContain(".datefield > input");
  // `.datefield input` would reach every input inside the field.
  expect(css).not.toMatch(/\.datefield(\.\w+|:has\([^)]*\))*\s+input/);
});
