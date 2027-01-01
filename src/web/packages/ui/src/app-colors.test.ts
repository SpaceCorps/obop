import { readdirSync } from "node:fs";
import { describe, expect, it } from "vite-plus/test";
import { appColor, appIconName } from "./app-colors.ts";
import { contrast } from "./colors.ts";

describe("the Equipment tile", () => {
  it("has a glyph of its own, not the generic one", () => {
    expect(appIconName("equipment", "Equipment")).toBe("equipment");
  });

  it("has a colour of its own that keeps the white glyph above 3:1", () => {
    const colour = appColor("equipment", "Equipment");
    expect(contrast("#ffffff", colour)).toBeGreaterThan(3);
    for (const other of ["inventory", "fleet", "hr", "subscriptions", "purchase"])
      expect(colour, other).not.toBe(appColor(other));
  });
});

describe("first-party messaging extensions", () => {
  it("uses the native Connectors glyph and accessible tile color", () => {
    for (const id of [
      "discord_connector",
      "telegram_connector",
      "whatsapp_connector",
      "instagram_connector",
    ]) {
      expect(appIconName(id), id).toBe("connectors");
      expect(appColor(id), id).toBe(appColor("connectors"));
      expect(contrast("#ffffff", appColor(id)), id).toBeGreaterThan(3);
    }
  });
});

describe("every app that ships", () => {
  const packages = readdirSync(new URL("../../../../packages/", import.meta.url))
    .filter((f) => f.endsWith(".toml"))
    .map((f) => f.slice(0, -5));
  const builtIn = ["base", "product", "crm", "sales", "invoicing", "connectors", "mileage"];
  const native = ["platform", "files", "jobs", "mail", "ai"];

  it("has a glyph of its own or of the app it extends, not the generic one (U054)", () => {
    expect(packages.length).toBeGreaterThan(20);
    const generic = [...packages, ...builtIn, ...native].filter((id) => appIconName(id) === "app");
    expect(generic).toEqual([]);
  });

  it("keeps the white glyph above 3:1 on the new tiles", () => {
    for (const id of ["events", "venue_bookings", "files", "jobs", "mail", "ai"])
      expect(contrast("#ffffff", appColor(id)), id).toBeGreaterThan(3);
  });
});
