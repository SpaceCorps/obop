// The day of a new record is the company's: the instance's time zone when it has one, the device's
// day when it was given none (UTC).
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { setTime, type ModelMeta } from "./api.ts";
import { companyDay, isoDate } from "./format.ts";
import { newDefaults } from "./presentation.ts";

const entry = {
  name: "timesheets_entry",
  fields: [{ name: "date", kind: "date", required: true }],
  actions: [],
} as unknown as ModelMeta;

describe("the company's day", () => {
  afterEach(() => {
    vi.useRealTimers();
    setTime(undefined);
  });

  it("is the day in the instance's zone", () => {
    vi.useFakeTimers({ now: new Date("2026-11-30T23:30:00Z") });
    setTime("Europe/Berlin");
    expect(companyDay()).toBe("2026-12-01");
    expect(newDefaults(entry).date).toBe("2026-12-01");
    setTime("America/New_York");
    expect(newDefaults(entry).date).toBe("2026-11-30");
  });

  it("is the device's day while the instance has no zone", () => {
    vi.useFakeTimers({ now: new Date("2026-11-30T23:30:00Z") });
    setTime(undefined);
    expect(newDefaults(entry).date).toBe(isoDate(new Date()));
  });
});
