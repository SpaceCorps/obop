// @vitest-environment jsdom
// The calendar view, mounted on records it holds: what an event says and how it looks.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { CalendarView } from "./CalendarView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const show: ModelMeta = {
  name: "events_event",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    field("name", { required: true }),
    field("starts", { kind: "datetime", required: true }),
    field("ends", { kind: "datetime" }),
  ],
  actions: [],
};

let container: HTMLDivElement;
let root: Root;

async function mount(model: ModelMeta, rows: Row[], others: ModelMeta[] = []) {
  const props = {
    model,
    title: "Event",
    fields: model.fields,
    rows,
    state: emptyState(),
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    newWith: () => {},
  } as unknown as ViewProps;
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "events", name: "Events", models: [model, ...others] }]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={(name) => `#/x/${name}`}
      >
        <CalendarView {...props} />
      </DataProvider>,
    );
  });
}
const button = (label: string) =>
  [...container.querySelectorAll("button")].find((b) => b.textContent === label)!;
const click = (el: Element) =>
  act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
const chips = () => [...container.querySelectorAll(".cal-ev")].map((e) => e.textContent);

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-26T12:00:00Z"));
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("a night over midnight", () => {
  it("says when it ends, in the month too", async () => {
    await mount(show, [
      { id: "n", name: "Club night", starts: "2026-12-26T23:00:00Z", ends: "2026-12-27T05:00:00Z" },
    ]);
    await click(button("Month"));
    // Saturday ends this region's week, so the bar goes on into the next row without its times.
    expect(chips()).toEqual(["23:00–05:00 Club night", "Club night"]);
  });
});
