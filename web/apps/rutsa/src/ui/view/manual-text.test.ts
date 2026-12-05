import { describe, expect, test } from "vite-plus/test";
import { clockOf, problemText } from "./manual-text.ts";

describe("the words of a problem of Manual add", () => {
  test("too far names the most km, written as the language writes numbers", () => {
    expect(problemText("km_too_far", "km")).toBe("At most 2,000 km.");
  });

  test("too long names the most characters of its field", () => {
    expect(problemText("too_long", "name")).toBe("At most 100 characters.");
    expect(problemText("too_long", "note")).toBe("At most 1000 characters.");
  });

  test("any other problem is its own sentence", () => {
    expect(problemText("km_zero", "km")).toBe("The km must be more than 0.");
    expect(problemText("end_future", "duration")).toBe(
      "It would end after now: choose an earlier start.",
    );
  });
});

describe("a clock time as typed", () => {
  test("hours and minutes", () => {
    expect(clockOf("08:30")).toEqual({ hour: 8, minute: 30 });
    expect(clockOf("8:05")).toEqual({ hour: 8, minute: 5 });
  });

  test("anything else is none", () => {
    expect(clockOf("0830")).toBeNull();
    expect(clockOf("8:5")).toBeNull();
    expect(clockOf("")).toBeNull();
  });
});
