import { describe, it, expect } from "vite-plus/test";
import { observe, newer, reportsEnabled } from "./releases.ts";
import { issueLink } from "./capture.ts";

describe("release notifications", () => {
  const mod = (version: string) => ({ id: "inventory", name: "Inventory", models: [], version });
  it("shows the first illustrated release once even without a stored version", () => {
    const first = observe(undefined, "0.2.8", []);
    expect(first.pending).toEqual({ "@core": "" });
    const reload = observe(first, "0.2.8", []);
    expect(reload.pending).toEqual(first.pending);
    expect(observe({ ...reload, pending: {} }, "0.2.8", []).pending).toEqual({});
    expect(observe(undefined, "0.2.9", []).pending).toEqual({});
  });
  it("uses the first visit as baseline, keeps unread upgrades across reloads, ignores installs and rollbacks", () => {
    const first = observe(undefined, "0.2.7", [mod("0.8.1")]);
    expect(first.pending).toEqual({});
    const second = observe(first, "0.2.8", [mod("0.9.0"), { ...mod("1.0.0"), id: "extra" }]);
    expect(second.pending).toEqual({ "@core": "0.2.7", inventory: "0.8.1" });
    const third = observe(second, "0.2.8", [mod("0.9.0")]);
    expect(third.pending).toEqual(second.pending);
    expect(observe(third, "0.2.7", [mod("0.8.1")]).pending).toEqual({});
    expect(observe({ ...third, pending: {} }, "0.2.8", [mod("0.9.0")]).pending).toEqual({});
    expect(observe(third, "0.2.8", []).pending).toEqual({ "@core": "0.2.7" });
  });
  it("counts core modules once and compares versions semantically", () => {
    const builtIn = (v: string) => ({ ...mod(v), versioned_with_core: true });
    const old = observe(undefined, "0.2.9", [builtIn("0.2.9")]);
    expect(observe(old, "0.2.10", [builtIn("0.2.10")]).pending).toEqual({ "@core": "0.2.9" });
    expect(newer("1.0.0-rc.10", "1.0.0-rc.9")).toBe(true);
    expect(newer("1.0.0", "1.0.0-rc.9")).toBe(true);
    expect(newer("1.0.0+build2", "1.0.0+build1")).toBe(false);
  });
});
describe("public bug drafts", () => {
  it("defaults on only for SpaceCorps and respects both explicit choices", () => {
    const host = "spacecorps-obop.sliplane.app";
    expect(reportsEnabled({}, host)).toBe(true);
    expect(reportsEnabled({ bug_reports: false }, host)).toBe(false);
    expect(reportsEnabled({}, host + ".example.org")).toBe(false);
    expect(reportsEnabled({ bug_reports: true }, "local.test")).toBe(true);
  });
  it("includes only the reviewed comment and version, encoding query delimiters", () => {
    const draft = new URL(issueLink("Å & #1?\n&labels=owner", "1.2.3"));
    expect(draft.origin + draft.pathname).toBe("https://github.com/SpaceCorps/obop/issues/new");
    expect([...draft.searchParams]).toEqual([
      ["title", "[Bug] Å & #1?"],
      ["body", "Å & #1?\n&labels=owner\n\nCore version: 1.2.3"],
    ]);
  });
});
