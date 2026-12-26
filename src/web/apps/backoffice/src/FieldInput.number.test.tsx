// @vitest-environment jsdom
// A whole-number field keeps what was typed, so that Save can say what is wrong with it. As a
// type="number" input a browser in English dropped the comma of "2,5", and 25 was saved.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta } from "./api.ts";
import { fromEdit, type Edit } from "./edit.ts";
import { FieldInput } from "./fields.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const quantity: FieldMeta = {
  name: "quantity",
  kind: "number",
  description: "",
  class: "none",
  personal_data: false,
  required: true,
};

let container: HTMLDivElement;
let root: Root;
let held: Edit;
beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function Form({ field, readOnly }: { field: FieldMeta; readOnly?: boolean }) {
  const [value, setValue] = useState<Edit>("1");
  held = value;
  return <FieldInput field={field} value={value} onChange={setValue} readOnly={readOnly} />;
}
const show = (field: FieldMeta, readOnly?: boolean) => {
  act(() => root.render(<Form field={field} readOnly={readOnly} />));
  return container.querySelector("input")!;
};
/** Put `text` in the box as typing does, and give back what Save would make of it. */
function type(text: string, field = quantity) {
  const box = show(field);
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
  return { shown: box.value, saved: fromEdit(field, held) };
}
const refused = { error: "Quantity must be a whole number" };

describe("a whole-number field", () => {
  it.each(["2,5", "2.5", "1.000", "abc", "-"])("keeps %s as typed and refuses it", (text) => {
    expect(type(text)).toEqual({ shown: text, saved: refused });
  });

  it.each([
    ["3", 3],
    ["0", 0],
    ["-2", -2],
    [" 12 ", 12],
  ])("saves %s", (text, value) => {
    expect(type(text)).toEqual({ shown: text, saved: { value } });
  });

  it("still says when it is empty or outside its range", () => {
    expect(type("").saved).toEqual({ error: "Quantity is required" });
    expect(type("", { ...quantity, required: false }).saved).toEqual({ value: null });
    const ranged = { ...quantity, min: 0, max: 100 };
    expect(type("101", ranged).saved).toEqual({
      error: "Quantity must be at most 100; this is 101",
    });
    expect(type("-1", ranged).saved).toEqual({ error: "Quantity must be at least 0; this is -1" });
  });

  it("opens the number keyboard of a phone, and can be read-only", () => {
    expect(show(quantity).inputMode).toBe("numeric");
    expect(show(quantity).readOnly).toBe(false);
    expect(show(quantity, true).readOnly).toBe(true);
  });
});
