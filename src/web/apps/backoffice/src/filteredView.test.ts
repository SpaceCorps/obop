// @vitest-environment jsdom
// Which view a link with a search names (U223): the list for a page that would open on the week
// grid or the calendar, which show one week or month of what the search finds; nothing otherwise.
import { afterEach, describe, expect, it } from "vite-plus/test";
import type { ModelMeta } from "./api.ts";
import { filteredView } from "./filteredView.ts";

const model = (default_view: string) =>
  ({ name: "x_entry", fields: [], actions: [], ui: { default_view } }) as unknown as ModelMeta;

afterEach(() => localStorage.clear());

describe("the view of a link with a search", () => {
  it("is the list where the page would open a week or a month", () => {
    expect(filteredView(model("grid"))).toBe("list");
    expect(filteredView(model("calendar"))).toBe("list");
    expect(filteredView(model("list"))).toBeUndefined();
    expect(filteredView(model("kanban"))).toBeUndefined();
    expect(filteredView(undefined)).toBeUndefined();
  });

  it("follows the view the person chose before", () => {
    localStorage.setItem("obop-view-x_entry", "calendar");
    expect(filteredView(model("list"))).toBe("list");
    localStorage.setItem("obop-view-x_entry", "list");
    expect(filteredView(model("grid"))).toBeUndefined();
  });
});
