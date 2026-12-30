import { expect, it } from "vite-plus/test";
import { monthDays, selectedPeriodDay, shiftMonth } from "./gridModel.ts";
import { reviewTime } from "./timeReview.ts";

it("uses the full calendar month, including leap day and year changes", () => {
  expect(selectedPeriodDay({ week: "", month: "2024-02" }, "2024-03-15")).toBe("2024-02-01");
  expect(monthDays("2024-02").at(-1)).toBe("2024-02-29");
  expect(monthDays("2025-02")).toHaveLength(28);
  expect(shiftMonth("2025-01", -1)).toBe("2024-12");
  expect(shiftMonth("2024-12", 1)).toBe("2025-01");
});
const row = (id: string, start_minute?: number, minutes = 60, worker = "a") => ({
  id,
  worked_on: "2025-02-04",
  task_id: id,
  start_minute,
  minutes,
  worker,
});
it("compares intervals across tasks per worker and day including nested overlaps", () => {
  const checked = reviewTime([
    row("a", 0, 180),
    row("b", 20),
    row("c", 120),
    row("d", 180),
    row("e", 0, 60, "b"),
    { ...row("f", 0), worked_on: "2025-02-05" },
  ]);
  expect(checked.map((f) => f.entry.id)).toEqual(["a", "b", "c"]);
  expect(checked.every((f) => f.issues.has("overlap"))).toBe(true);
});
it("separates missing times and suspected duplicates from proven overlaps", () => {
  const checked = reviewTime([
    row("a"),
    { ...row("a"), id: "b" },
    row("c", 1430, 1400),
    row("d", 0, 0),
  ]);
  expect(checked[0]!.issues).toEqual(new Set(["long", "duplicate", "untimed"]));
  expect(checked[2]!.issues.has("midnight")).toBe(true);
  expect(checked[3]!.issues.has("empty")).toBe(true);
});
