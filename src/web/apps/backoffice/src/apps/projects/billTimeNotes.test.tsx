// @vitest-environment jsdom
// What a bill leaves out is said before the draft is made: the preview shows the server's notes.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { BillTimeAction } from "./BillTime.tsx";

const NOTE = "approved time entries not marked billable, left out: 2 (2.50 h)";

const data = vi.hoisted(() => ({
  models: new Map([
    ["invoice", { model: { can_create: true, actions: [] } }],
    ["timesheets_entry", { model: { actions: [{ id: "timesheets_entry.approve" }] } }],
  ]),
  run: vi.fn(),
}));
vi.mock("../../data.tsx", () => ({ useData: () => data }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const button = (text: string) =>
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === text)!;

describe("the preview of Bill time", () => {
  it("shows what the server left out", async () => {
    data.run.mockResolvedValue({
      kind: "ok",
      value: { entries: 1, hours: "1.00", net: 9000, lines: [], notes: [NOTE] },
    });
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    const props = {
      row: { id: "p1", customer_id: "c1", hourly_rate: 9000 },
      fields: [],
      busy: false,
    } as unknown as Parameters<typeof BillTimeAction>[0];
    act(() => root.render(<BillTimeAction {...props} />));
    act(() => button("Bill time").click());
    await act(async () => {
      button("Preview").click();
      await new Promise((done) => setTimeout(done, 0));
    });
    expect(data.run).toHaveBeenCalled();
    expect(document.body.textContent).toContain(NOTE);
    act(() => root.unmount());
    container.remove();
  });
});
