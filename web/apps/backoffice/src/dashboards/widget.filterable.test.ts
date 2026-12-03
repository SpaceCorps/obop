// A widget condition never names a kind with no sort key: the server refuses every filter on a
// json value or a list of texts, "is set" included (D104).
import { describe, expect, it } from "vite-plus/test";
import type { FieldMeta } from "../api.ts";
import { filterable } from "./WidgetForm.tsx";

const field = (kind: FieldMeta["kind"]): FieldMeta => ({
  name: "f",
  kind,
  description: "",
  class: "none",
  personal_data: false,
  required: false,
});

describe("widget conditions on the kinds of D104", () => {
  it("offers numeric, which is tested for being set, and not json or a list of texts", () => {
    expect(filterable(field("numeric"))).toBe(true);
    expect(filterable(field("json"))).toBe(false);
    expect(filterable(field("text_list"))).toBe(false);
  });

  it("still offers the kinds it offered before", () => {
    for (const k of [
      "text",
      "number",
      "money",
      "date",
      "decimal",
      "bool",
      "select",
      "ref",
    ] as const)
      expect(filterable(field(k))).toBe(true);
  });
});
