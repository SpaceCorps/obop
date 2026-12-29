// @vitest-environment jsdom
// The week grid of the calendar: a night over midnight is two blocks, the week opens where its
// events are, and what is out of sight is counted and reached.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { CalEvent } from "./calendarModel.ts";
import { TimeGrid, type TimeGridProps } from "./TimeGrid.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const DAYS = ["21", "22", "23", "24", "25", "26", "27"].map((d) => `2026-12-${d}`);
const ev = (
  id: string,
  start: string,
  startMin: number,
  endMin: number,
  end = start,
): CalEvent => ({
  row: { id },
  start,
  end,
  startMin,
  endMin,
});

let container: HTMLDivElement;
let root: Root;
/** The grid shows eleven hours of 48 px. */
const HEIGHT = 11 * 48;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  Object.defineProperty(HTMLElement.prototype, "clientHeight", {
    configurable: true,
    get: () => HEIGHT,
  });
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
  delete (HTMLElement.prototype as { scrollIntoView?: unknown }).scrollIntoView;
});

async function show(events: CalEvent[], selectedId = "", over: Partial<TimeGridProps> = {}) {
  await act(async () => {
    root.render(
      <TimeGrid
        days={DAYS}
        events={events}
        today="2026-12-01"
        selectedId={selectedId}
        label={(e) => e.row.id}
        tone={() => "t-accent"}
        onOpen={() => {}}
        {...over}
      />,
    );
  });
}
const scroller = () => container.querySelector<HTMLDivElement>(".tg-scroll")!;
const blocks = (day: number) =>
  [...container.querySelectorAll(".tg-day")[day]!.querySelectorAll(".tg-ev")].map((b) =>
    b.getAttribute("aria-label"),
  );
const off = () => [...container.querySelectorAll(".tg-off")].map((b) => b.textContent);

describe("the week grid", () => {
  it("draws a night over midnight on both days, with its times", async () => {
    await show([ev("club", "2026-12-26", 1380, 300, "2026-12-27")]);
    expect(blocks(5)).toEqual(["23:00–24:00, club"]);
    expect(blocks(6)).toEqual(["00:00–05:00, club"]);
    expect(container.querySelector(".tg-allday")).toBeNull();
  });

  it("opens where the events are and says how many are out of sight", async () => {
    await show([
      ev("early", "2026-12-21", 420, 480),
      ...[19, 20, 21].map((h) => ev(`show${h}`, "2026-12-22", h * 60, h * 60 + 60)),
    ]);
    // Half a label above the hour, so that its label is whole (D30).
    expect(scroller().scrollTop).toBe(13 * 48 - 9);
    expect(off()).toEqual(["1 more above"]);
    await act(async () => {
      container.querySelector<HTMLButtonElement>(".tg-off")!.click();
      scroller().dispatchEvent(new Event("scroll"));
    });
    expect(scroller().scrollTop).toBe(6 * 48 - 9);
    expect(off()).toEqual(["3 more below"]);
  });

  it("brings the selected event into view", async () => {
    const seen: string[] = [];
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
      seen.push(this.getAttribute("aria-label")!);
    };
    const events = [ev("first", "2026-12-21", 420, 480), ev("late", "2026-12-22", 1320, 1380)];
    await show(events);
    expect(seen).toEqual([]);
    await show(events, "late");
    expect(seen).toEqual(["22:00–23:00, late"]);
  });

  it("gives a block the lines it has room for, so none is cut through (D5, P5)", async () => {
    await show([
      ev("quarter", "2026-12-21", 420, 465),
      ev("hour", "2026-12-22", 600, 660),
      ev("morning", "2026-12-23", 540, 720),
    ]);
    const block = (day: number) =>
      container.querySelectorAll(".tg-day")[day]!.querySelector("button")!;
    const lines = (day: number) => block(day).style.getPropertyValue("--tg-lines");
    expect(block(0).classList.contains("short")).toBe(true);
    expect(block(1).classList.contains("one")).toBe(true);
    expect(lines(1)).toBe("1");
    expect(block(2).className).not.toMatch(/\b(short|one)\b/);
    expect(lines(2)).toBe("6");
  });
});
