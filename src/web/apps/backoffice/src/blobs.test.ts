import { afterEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { downloadPath, formatBytes } from "./blobs.ts";

describe("a size in bytes", () => {
  afterEach(async () => {
    provideCatalogue("en", {});
    await setLanguage("en", false);
  });
  it("writes the decimal mark of the person's language", async () => {
    expect(formatBytes(2 * 1024 * 1024)).toBe("2.0 MiB");
    provideCatalogue("de", {});
    await setLanguage("de", false);
    expect(formatBytes(2 * 1024 * 1024)).toBe("2,0 MiB");
    expect(formatBytes(25 * 1024 * 1024)).toBe("25 MiB");
    expect(formatBytes(1536)).toBe("2 KiB");
  });
});

describe("the URL of a download", () => {
  it("names the record it comes from, so the file is named as that record holds it (K55)", () => {
    expect(downloadPath("abc", { model: "document", record: "01a1", field: "file" })).toBe(
      "/api/blobs/abc?model=document&record=01a1&field=file",
    );
  });
  it("is the bare blob without a record", () => {
    expect(downloadPath("abc")).toBe("/api/blobs/abc");
  });
  it("escapes what it carries", () => {
    expect(downloadPath("abc", { model: "a&b", record: "r=1", field: "f g" })).toBe(
      "/api/blobs/abc?model=a%26b&record=r%3D1&field=f+g",
    );
  });
});
