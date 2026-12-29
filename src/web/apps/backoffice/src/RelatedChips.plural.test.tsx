// @vitest-environment jsdom
// A related button names the records in the plural, in English also for a package that declares no
// plural: the same helper as the sidebar and the list headings.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModuleMeta } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RelatedChips } from "./RelatedChips.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const events = {
  id: "events",
  name: "Events",
  models: [
    { name: "events_event", description: "", fields: [], actions: [] },
    {
      name: "events_attendee",
      description: "",
      fields: [
        { name: "event_id", kind: "ref", to: "events_event", class: "none", description: "" },
      ],
      actions: [],
    },
  ],
} as unknown as ModuleMeta;

it("names the related records in the English plural without a declared one", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      Response.json({
        value: { rows: [], total: 3, groups: [{ key: {}, count: 3, measures: {} }] },
        denied: [],
      }),
    ),
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[events]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => "#/events/events_attendee"}
      >
        <RelatedChips model={events.models[0]!} id="e1" />
      </DataProvider>,
    ),
  );
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  expect(container.querySelector("a.smartbtn .smart-name")?.textContent).toBe("Attendees");
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
