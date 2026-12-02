import { describe, expect, test } from "vite-plus/test";
import { RELEASE_MANIFEST, releaseManifest } from "./release-manifest.ts";

// `expo config --type introspect` does not run a dangerous mod, so the file is checked here and in
// a built APK (`adb shell dumpsys package org.obop.rutsa` lists no `INTERNET`).
describe("the manifest of the release build", () => {
  test("removes INTERNET from the merged manifest, and nothing else", () => {
    const xml = releaseManifest();
    const permissions = [...xml.matchAll(/<uses-permission [^>]*\/>/g)].map((m) => m[0]);
    expect(permissions).toEqual([
      '<uses-permission android:name="android.permission.INTERNET" tools:node="remove" />',
    ]);
    expect(xml).toContain('xmlns:tools="http://schemas.android.com/tools"');
  });

  test("is the manifest of the release build type only, so the debug build keeps Metro", () => {
    expect(RELEASE_MANIFEST.replaceAll("\\", "/")).toBe("app/src/release/AndroidManifest.xml");
  });
});
