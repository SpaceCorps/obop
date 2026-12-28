// Which toasts stay when a new one comes (U158).
import { describe, expect, it } from "vite-plus/test";
import { withToast, type AppToast } from "./AppToasts.ts";

let id = 0;
const toast = (text: string, tone: AppToast["tone"], about?: string): AppToast => ({
  id: ++id,
  text,
  tone,
  ...(about ? { about } : {}),
});
const all = (...made: AppToast[]) => made.reduce(withToast, [] as AppToast[]).map((t) => t.text);

describe("the toasts on screen", () => {
  it("leaves only the success once the form that was refused is saved", () => {
    expect(
      all(
        toast("Fix the highlighted fields first", "error", "a"),
        toast("Document created", "ok", "a"),
      ),
    ).toEqual(["Document created"]);
  });

  it("shows the same message once", () => {
    const refusal = () => toast("Fix the highlighted fields first", "error", "a");
    expect(all(refusal(), refusal(), refusal())).toEqual(["Fix the highlighted fields first"]);
    expect(all(toast("Down", "error"), toast("Down", "error"))).toEqual(["Down"]);
  });

  it("keeps what speaks of something else", () => {
    expect(all(toast("Upload failed", "error"), toast("Name is required", "error", "a"))).toEqual([
      "Upload failed",
      "Name is required",
    ]);
    expect(all(toast("Name is required", "error", "a"), toast("Saved", "ok", "b"))).toEqual([
      "Name is required",
      "Saved",
    ]);
  });

  it("keeps a success that a later refusal of the same form does not undo", () => {
    expect(all(toast("Saved", "ok", "a"), toast("Confirm was refused", "error", "a"))).toEqual([
      "Saved",
      "Confirm was refused",
    ]);
  });

  it("keeps one success, the newest, and at most three in all", () => {
    expect(all(toast("Saved", "ok"), toast("Done", "ok"))).toEqual(["Done"]);
    expect(
      all(toast("1", "error"), toast("2", "error"), toast("3", "info"), toast("4", "error")),
    ).toEqual(["2", "3", "4"]);
  });
});
