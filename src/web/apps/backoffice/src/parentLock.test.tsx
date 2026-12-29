// @vitest-environment jsdom
// A guest of a finished event is frozen with it: once the event is loaded, Check in is greyed out
// with the reason instead of being offered and refused.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { markActionOnly, type FieldMeta, type ModelMeta, type ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RecordPanel } from "./RecordPanel.tsx";
import { notForRecord } from "./workflow.ts";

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
const model = (name: string, extra: Partial<ModelMeta>): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [],
  actions: [],
  ...extra,
});
const event = model("events_event", {
  fields: [field("name"), field("state", { kind: "select", options: ["announced", "done"] })],
  guard: {
    immutable_when: { field: "state", values: ["done"] },
    message: "A done or cancelled event cannot be changed.",
  },
});
const attendee = model("events_attendee", {
  fields: [
    field("event_id", { kind: "ref", to: "events_event" }),
    field("name"),
    field("state", { kind: "select", options: ["expected", "checked_in"] }),
  ],
  guard: { children_of: "event_id" },
  actions: [
    {
      id: "events_attendee.check_in",
      description: "",
      needs_approval: false,
      field: "state",
      from: "expected",
      to: "checked_in",
      ui: { primary: true },
    },
  ],
});
const modules: ModuleMeta[] = [{ id: "events", name: "Events", models: [event, attendee] }];
markActionOnly(modules);

afterEach(() => vi.unstubAllGlobals());

it("greys out Check in for a guest of a finished event, with the reason", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) =>
      Response.json(
        String(url).includes("/events_event/")
          ? { value: { rows: [{ id: "e1", name: "Fair", state: "done" }], total: 1 }, denied: [] }
          : { value: { rows: [], total: 0 }, denied: [] },
      ),
    ),
  );
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <RecordPanel
          model={attendee}
          fields={attendee.fields}
          row={{ id: "a1", event_id: "e1", name: "Sam", state: "expected" }}
          defaults={{}}
          withheld={[]}
          title="Attendee"
          onClose={() => {}}
          onSaved={() => {}}
        />
      </DataProvider>,
    ),
  );
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  const checkIn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === "Check in",
  );
  expect(checkIn?.getAttribute("aria-disabled")).toBe("true");
  expect(notForRecord(attendee, attendee.actions[0]!, { id: "a1", event_id: "e1" })).toBe(
    "A done or cancelled event cannot be changed.",
  );
  await act(async () => root.unmount());
  container.remove();
});

it("leaves an action of a child whose parent is only append only, as the server does", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const log = model("events_log", {
    fields: [field("name")],
    guard: { append_only: true, message: "An entry is never changed." },
  });
  const note = model("events_note", {
    fields: [
      field("log_id", { kind: "ref", to: "events_log" }),
      field("state", { kind: "select", options: ["open", "read"] }),
    ],
    guard: { children_of: "log_id" },
    actions: [{ ...attendee.actions[0]!, id: "events_note.read", from: "open", to: "read" }],
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      Response.json({ value: { rows: [{ id: "l1", name: "Log" }], total: 1 }, denied: [] }),
    ),
  );
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "events", name: "Events", models: [log, note] }]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        {null}
      </DataProvider>,
    ),
  );
  const row = { id: "n1", log_id: "l1", state: "open" };
  // The first look loads the parent's rows; the second reads them.
  notForRecord(note, note.actions[0]!, row);
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  expect(notForRecord(note, note.actions[0]!, row)).toBe("");
  await act(async () => root.unmount());
});
