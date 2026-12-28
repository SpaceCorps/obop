// @vitest-environment jsdom
// "Service costs this year" is one calendar year, and the list behind the tile holds the same
// services as its sum: a service of last year or one dated next year is in neither.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import { DataProvider } from "../../data.tsx";
import { decodeState } from "../../query.ts";
import { FleetHome } from "./FleetHome.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const app: App = {
  id: "fleet",
  name: "Fleet",
  color: "blue",
  module: { id: "fleet", name: "Fleet", models: [] },
};

let container: HTMLDivElement;
let root: Root;
let sums: unknown[];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-24T12:00:00"));
  sums = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: { body?: string }) => {
      const body = JSON.parse(init?.body ?? "{}");
      if (url.includes("fleet_vehicle_service/search") && body.aggregate) sums.push(body.filter);
      return new Response(JSON.stringify({ value: { rows: [], total: 0, groups: [] } }));
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("service costs this year", () => {
  it("sums one calendar year and lists the same services behind the tile", async () => {
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[app.module]}
          apps={[app]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <FleetHome app={app} />
        </DataProvider>,
      );
    });
    expect(sums).toEqual([
      [
        { field: "state", op: "eq", value: "done" },
        { field: "service_on", op: "gte", value: "2026-01-01" },
        { field: "service_on", op: "lte", value: "2026-12-31" },
      ],
    ]);
    const tile = [...container.querySelectorAll("a")].find((a) =>
      a.textContent?.includes("Service costs this year"),
    )!;
    const link = tile.getAttribute("href")!;
    const state = new URLSearchParams(link.slice(link.indexOf("?") + 1)).get("st")!;
    expect(decodeState(state).facets).toEqual([
      { op: "is", f: "state", v: ["done"] },
      { op: "range", f: "service_on", min: "2026-01-01", max: "2026-12-31" },
    ]);
  });
});

const field = (name: string, kind: string) => ({ name, kind, class: "none", description: "" });
const fleetModel = (name: string) => ({
  name,
  description: "",
  fields: [field("name", "text")],
  actions: [],
  can_create: true,
  can_bulk_create: true,
});
const fleet: App = {
  ...app,
  module: {
    id: "fleet",
    name: "Fleet",
    models: [fleetModel("fleet_vehicle"), fleetModel("fleet_vehicle_service")],
  } as unknown as App["module"],
};

/** The server with this many vehicles, all available, and no services. */
function serverWith(vehicles: number) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const total = url.includes("fleet_vehicle/") ? vehicles : 0;
      const groups = total ? [{ key: { state: "available" }, count: total, measures: {} }] : [];
      return Response.json({ value: { rows: [], total, groups }, denied: [] });
    }),
  );
}

async function home() {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[fleet.module]}
        apps={[fleet]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <FleetHome app={fleet} />
      </DataProvider>,
    );
  });
  for (let i = 0; i < 3; i++) await act(async () => new Promise((r) => setTimeout(r, 0)));
  return container.textContent ?? "";
}

const buttons = () => [...container.querySelectorAll("button")].map((b) => b.textContent?.trim());

describe("a fleet with no vehicles (U091)", () => {
  it("offers the first vehicle instead of a service, zeros and green ticks", async () => {
    serverWith(0);
    const text = await home();
    expect(text).toContain("No vehicles yet");
    expect(buttons()).toContain("Create the first vehicle");
    expect(buttons()).toContain("Import a CSV file");
    expect(buttons()).not.toContain("Plan a service");
    expect(text).not.toContain("No service is planned.");
  });

  it("shows the figures again once there is a vehicle, and counts the records", async () => {
    serverWith(2);
    const text = await home();
    expect(text).not.toContain("No vehicles yet");
    expect(buttons()).toContain("Plan a service");
    expect(text).toContain("No service is planned.");
    const lists = [...container.querySelectorAll(".ov-lists li")].map((li) => li.textContent);
    expect(lists[0]).toContain("2");
  });
});
