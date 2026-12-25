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
