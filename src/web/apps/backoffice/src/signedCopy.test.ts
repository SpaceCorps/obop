import { describe, expect, it } from "vite-plus/test";
import { copyStatus, madeCopyLink } from "./signLinks.ts";

describe("the link to the signed copy", () => {
  it("takes a /signed/ path or address and nothing else", () => {
    const o = "https://inst.test";
    expect(madeCopyLink({ link: "/signed/d/t", expires_at: "2030-01-01T00:00:00Z" }, o)).toEqual({
      href: "https://inst.test/signed/d/t",
      expiresAt: "2030-01-01T00:00:00Z",
    });
    expect(madeCopyLink({ link: "https://pub.test/signed/d/t" }, o)?.href).toBe(
      "https://pub.test/signed/d/t",
    );
    expect(madeCopyLink({ link: "/sign/r/t" }, o)).toBeNull();
    expect(madeCopyLink({ link: "javascript:alert(1)" }, o)).toBeNull();
    expect(madeCopyLink({ link: "/signed/d/t?x=1" }, o)).toBeNull();
    expect(madeCopyLink(null, o)).toBeNull();
  });
  it("reads as revoked, expired or active", () => {
    const now = Date.parse("2030-01-01T00:00:00Z");
    expect(copyStatus({ id: "a", expires_at: "2030-02-01T00:00:00Z" }, now)).toBe("active");
    expect(copyStatus({ id: "a", expires_at: "2029-12-01T00:00:00Z" }, now)).toBe("expired");
    expect(copyStatus({ id: "a", expires_at: "" }, now)).toBe("expired");
    expect(
      copyStatus(
        { id: "a", expires_at: "2030-02-01T00:00:00Z", revoked_at: "2029-12-31T00:00:00Z" },
        now,
      ),
    ).toBe("revoked");
  });
});
