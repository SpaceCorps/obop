import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { withDangerousMod, type ConfigPlugin } from "expo/config-plugins";

/**
 * Where the manifest of the release build goes in the generated `android/` folder: Gradle merges
 * it over the main manifest and the manifests of the libraries for `assembleRelease` only.
 */
export const RELEASE_MANIFEST = join("app", "src", "release", "AndroidManifest.xml");

/**
 * The manifest of the release build: it removes `INTERNET`, which React Native declares, from the
 * merged manifest. Rutsa sends nothing anywhere and no code of it touches the network, so Android
 * itself keeps the routes on the phone. The debug build (`vp run start`) keeps the permission: the
 * development client loads its bundle from Metro over the network.
 */
export function releaseManifest(): string {
  return [
    "<!-- Written by config/release-manifest.ts at expo prebuild. -->",
    '<manifest xmlns:android="http://schemas.android.com/apk/res/android"',
    '    xmlns:tools="http://schemas.android.com/tools">',
    '    <uses-permission android:name="android.permission.INTERNET" tools:node="remove" />',
    "</manifest>",
    "",
  ].join("\n");
}

/** Writes `releaseManifest` into the generated Android project. */
export const withReleaseWithoutInternet: ConfigPlugin = (config) =>
  withDangerousMod(config, [
    "android",
    (c) => {
      const path = join(c.modRequest.platformProjectRoot, RELEASE_MANIFEST);
      mkdirSync(join(path, ".."), { recursive: true });
      writeFileSync(path, releaseManifest());
      return c;
    },
  ]);
