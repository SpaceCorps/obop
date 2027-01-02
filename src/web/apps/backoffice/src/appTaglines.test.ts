// Every app obop ships has a short line on the home screen, in every language (U053).
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vite-plus/test";
import de from "../locales/de/messages.json";
import es from "../locales/es/messages.json";
import fi from "../locales/fi/messages.json";
import fr from "../locales/fr/messages.json";
import pl from "../locales/pl/messages.json";
import sv from "../locales/sv/messages.json";
import { appTagline } from "./appTaglines.ts";

const here = new URL(".", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1");
const PACKAGES = join(here, "../../../../packages");

/** The modules built into the server that have an app of their own on the home screen. */
const BUILT_IN = [
  "base",
  "product",
  "crm",
  "sales",
  "invoicing",
  "calendar",
  "connectors",
  "mileage",
  "jobs",
  "mail",
];

/** The ids of the bundled packages whose app is on the launcher. */
const packaged = readdirSync(PACKAGES)
  .filter((f) => f.endsWith(".toml"))
  .map((f) => readFileSync(join(PACKAGES, f), "utf8"))
  .filter((text) => !/^launcher\s*=\s*false/m.test(text))
  .map((text) => /^\[module\]\r?\n(?:.*\r?\n)*?id\s*=\s*"([^"]+)"/m.exec(text)![1]!);

const ids = [...BUILT_IN, ...packaged];
const catalogues: Record<string, Record<string, string>> = { de, es, fi, fr, pl, sv };
const length = (s: string) => [...s].length;

describe("the line under an app on the home screen", () => {
  it("exists for every app obop ships and is short", () => {
    expect(packaged).toContain("pos");
    const missing = ids.filter((id) => !appTagline(id));
    expect(missing).toEqual([]);
    expect(ids.filter((id) => length(appTagline(id)!) > 40)).toEqual([]);
  });

  it.each(Object.keys(catalogues))("is translated and short in %s", (lang) => {
    const wrong = ids.filter((id) => {
      const text = catalogues[lang]![`app tagline\u0004${appTagline(id)}`];
      return !text || length(text) > 40;
    });
    expect(wrong).toEqual([]);
  });

  it("is absent for an app obop does not ship, which shows its summary", () => {
    expect(appTagline("my_module")).toBeUndefined();
    expect(appTagline("toString")).toBeUndefined();
  });
});
