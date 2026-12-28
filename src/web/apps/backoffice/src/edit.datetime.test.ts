// A date and time that is missing its time says so, in the person's own date format (U182).
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta } from "./api.ts";
import { validate } from "./edit.ts";

const startsAt: FieldMeta = {
  name: "starts_at",
  kind: "datetime",
  description: "",
  class: "none",
  personal_data: false,
  required: true,
};
const says = (text: string) => validate([startsAt], () => text).starts_at;

describe("a date and time", () => {
  beforeEach(async () => {
    provideCatalogue("de", {});
    await setLanguage("de", false);
  });

  it("asks for the time when only the day is there", () => {
    for (const day of ["28.12.2026", "2026-12-28"])
      expect(says(day)).toBe("Starts at needs a time, for example 28.12.2026 14:30");
  });

  it("shows the person's date format in the general message too", () => {
    expect(says("next week")).toBe(
      "Starts at must be a date and time like 29.03.2026 14:30, in UTC",
    );
  });
});
