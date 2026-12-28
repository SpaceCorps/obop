// Which toasts are left after one more (U202).
import { expect, it } from "vite-plus/test";
import { withToast, type AppToast } from "./AppToasts.ts";

it("takes back the note of a form check once something succeeds, and no other error", () => {
  const before: AppToast[] = [
    { id: 1, text: "Fix the highlighted fields first", tone: "error", untilOk: true },
    { id: 2, text: "The connection was lost", tone: "error" },
  ];
  const after = withToast(before, { id: 3, text: "Lead created", tone: "ok" });
  expect(after.map((x) => x.text)).toEqual(["The connection was lost", "Lead created"]);
  // Another error does not take it back.
  expect(withToast(before, { id: 4, text: "No", tone: "error" })).toHaveLength(3);
});
