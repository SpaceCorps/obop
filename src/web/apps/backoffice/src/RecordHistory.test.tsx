// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { RecordHistory } from "./RecordHistory.tsx";
import type { ModelMeta } from "./api.ts";

vi.mock("./data.tsx", () => ({ useData: () => ({ token: "reader" }) }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.unstubAllGlobals();
});

it("loads changes on demand, retries the same cursor and clears the previous record", async () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  const model = { name: "lead", fields: [] } as unknown as ModelMeta;
  const requests: { id: string; after?: number }[] = [];
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    expect(path.split("?")[0]).toBe("/api/lead/history");
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer reader");
    const body = JSON.parse(String(init.body));
    requests.push(body);
    if (requests.length === 2)
      return new Response(JSON.stringify({ error: "failed" }), { status: 400 });
    const value =
      body.id === "other"
        ? []
        : Array.from({ length: body.after ? 1 : 21 }, (_, i) => ({
            seq: (body.after ?? 22) - i - 1,
            at: "2027-01-01T10:00:00Z",
            op: body.after ? "create" : "update",
            actor: "Alice",
            agent: false,
            changed: ["name"],
          }));
    return new Response(JSON.stringify({ value, denied: [] }), {
      headers: { "content-type": "application/json" },
    });
  });
  const show = async (id: string) => {
    await act(async () => root.render(<RecordHistory model={model} row={{ id }} />));
  };
  const click = async (text: string) => {
    const button = Array.from(box.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(text),
    );
    expect(button).toBeDefined();
    await act(async () => button?.click());
  };
  await show("one");
  expect(requests).toHaveLength(0);
  await click("Change history");
  expect(box.querySelectorAll("time")).toHaveLength(20);
  expect(box.textContent).toContain("Alice");
  await click("Show older changes");
  expect(box.querySelector("[role=alert]")).toBeTruthy();
  await click("Try again");
  expect(requests[1]).toEqual({ id: "one", limit: 21, after: 2 });
  expect(requests[2]).toEqual(requests[1]);
  expect(box.querySelectorAll("time")).toHaveLength(21);
  expect(box.textContent).toContain("Created");
  await show("other");
  expect(box.textContent).not.toContain("Alice");
  expect(box.textContent).toContain("No changes recorded yet.");
  act(() => root.unmount());
});

it("shows localized changes including zero, false and a cleared value, and keeps private fields name-only", async () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  const model = {
    name: "lead",
    fields: [
      {
        name: "stage",
        kind: "select",
        option_labels: { pending: { en: "Awaiting review" }, closed: { en: "Won" } },
      },
      { name: "active", kind: "bool" },
      { name: "quantity", kind: "number" },
      { name: "priority", kind: "number" },
      { name: "score", kind: "number" },
      { name: "name", kind: "text" },
      { name: "category", kind: "select", personal_data: true },
      { name: "flag", kind: "bool", masked: true },
    ],
  } as unknown as ModelMeta;
  const value = [
    {
      seq: 1,
      at: "2027-01-01T10:00:00Z",
      op: "update",
      actor: "Alice",
      agent: false,
      changed: [
        "stage",
        "active",
        "quantity",
        "priority",
        "score",
        "name",
        "category",
        "flag",
        "removed",
      ],
      values: {
        stage: { before: "pending", after: "closed" },
        active: { before: false, after: true },
        quantity: { before: 0, after: 12 },
        priority: { before: 3, after: null },
        score: { after: 0 },
        name: { after: "sensitive" },
        category: { before: "sensitive" },
        flag: { after: false },
        removed: { after: "sensitive" },
        unlisted: { after: "sensitive" },
      },
    },
  ];
  vi.stubGlobal("fetch", async () => Response.json({ value, denied: [] }));
  await act(async () => root.render(<RecordHistory model={model} row={{ id: "one" }} />));
  await act(async () => box.querySelector("button")?.click());
  expect(box.querySelector(".fvalue")?.textContent).toBe(
    "Updated · Stage (Awaiting review → Won), Active (No → Yes), Quantity (0 → 12), Priority (3 → —), Score (— → 0), Name, Category, Flag, Removed",
  );
  act(() => root.unmount());
});
