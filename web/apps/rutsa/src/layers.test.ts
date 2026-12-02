import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vite-plus/test";
import { appDir, directImports } from "./test-support/imports.ts";

/**
 * What each part of the app may import, read from the sources (type imports included), so that the
 * layers stay as they are laid out:
 *
 * - `core/`: the rules, pure TypeScript; only `core/` and `@obop/trip-core`.
 * - `i18n/`: the texts; only `i18n/`.
 * - `native/`: the phone (Expo); never `ui/`.
 * - `ui/view/`: what the screens show, as pure functions; only `core/`, `i18n/` and `ui/view/`.
 * - `ui/components/` and `ui/trip-form/`: drawn from what they are given; never `native/`.
 * - The colours of the screens: `ui/look.ts` (and the theme of `@obop/ui-native`), no literal
 *   anywhere else.
 */

/** The sources of a folder of `src/`, without tests, as paths relative to the app. */
function sources(folder: string): string[] {
  const root = join(appDir, "src", folder);
  return (readdirSync(root, { recursive: true }) as string[])
    .map((name) => name.replaceAll("\\", "/"))
    .filter((name) => /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name))
    .map((name) => `src/${folder}/${name}`);
}

/** The imports of the sources of `folder` that `allowed` refuses, as "file -> import". */
function offenders(
  folder: string,
  allowed: { files: (path: string) => boolean; packages: (name: string) => boolean },
): string[] {
  return sources(folder).flatMap((file) => {
    const { files, packages } = directImports(file, true);
    return [
      ...files.filter((f) => !allowed.files(f)),
      ...packages.filter((p) => !allowed.packages(p)),
    ].map((bad) => `${file} -> ${bad}`);
  });
}

const under =
  (...folders: string[]) =>
  (path: string) =>
    folders.some((folder) => path.startsWith(`src/${folder}/`));
const none = () => false;

describe("the layers of the app", () => {
  test("core is pure: only core and @obop/trip-core", () => {
    expect(
      offenders("core", { files: under("core"), packages: (p) => p === "@obop/trip-core" }),
    ).toEqual([]);
  });

  test("the texts import only the texts", () => {
    expect(offenders("i18n", { files: under("i18n"), packages: none })).toEqual([]);
  });

  test("the phone's side never reaches into the screens", () => {
    expect(
      offenders("native", { files: (f) => !f.startsWith("src/ui/"), packages: () => true }),
    ).toEqual([]);
  });

  test("what the screens show is computed without the phone, React or React Native", () => {
    expect(
      offenders("ui/view", { files: under("core", "i18n", "ui/view"), packages: none }),
    ).toEqual([]);
  });

  test("the colours of the screens are in ui/look.ts or the theme, nowhere else", () => {
    const literal = /#[0-9a-fA-F]{3,8}\b|rgba?\(/;
    const found = [...sources("ui"), "App.tsx"]
      .filter((file) => file !== "src/ui/look.ts")
      .flatMap((file) =>
        readFileSync(join(appDir, file), "utf8")
          .split("\n")
          .map((line, i) => ({ line, at: `${file}:${i + 1}` }))
          .filter(({ line }) => literal.test(line))
          .map(({ at }) => at),
      );
    expect(found).toEqual([]);
  });

  test("the components draw what they are given and never reach the phone", () => {
    for (const folder of ["ui/components", "ui/trip-form"]) {
      expect(
        offenders(folder, { files: (f) => !f.startsWith("src/native/"), packages: () => true }),
      ).toEqual([]);
    }
  });
});
