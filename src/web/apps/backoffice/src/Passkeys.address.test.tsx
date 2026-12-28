// @vitest-environment jsdom
// Why passkeys cannot be used at an address is said in the reader's words, and only an
// administrator reads the name of the server's setting (U045).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { PasskeysSection } from "./Passkeys.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const list = (rp_id: string, is_admin: boolean) => ({
  available: false,
  unavailable_reason: "an English sentence of the server",
  rp_id,
  passkeys: [],
  max: 10,
  passwordless: false,
  passwordless_possible: false,
  totp: false,
  policy_requires_second_factor: false,
  is_admin,
});

afterEach(() => vi.unstubAllGlobals());

async function shown(rp_id: string, is_admin: boolean): Promise<string> {
  vi.stubGlobal("PublicKeyCredential", function PublicKeyCredential() {});
  vi.stubGlobal("navigator", { ...navigator, credentials: {} });
  vi.stubGlobal("fetch", async () => Response.json(list(rp_id, is_admin)));
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  await act(async () => root.render(<PasskeysSection token="t" notify={() => {}} />));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  const text = host.textContent ?? "";
  await act(async () => root.unmount());
  host.remove();
  return text;
}

it("words the reason by the address the server saw", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  for (const host of ["192.168.1.20", "[::1]", ""]) {
    const text = await shown(host, false);
    expect(text).toContain("opened by its name, not by a number address");
    expect(text).not.toContain("OBOP_PUBLIC_URL");
    expect(text).not.toContain("an English sentence of the server");
  }
  expect(await shown("10.0.0.1", true)).toContain("OBOP_PUBLIC_URL");
  expect(await shown("shop.example", false)).toContain("Passkeys need a secure connection");
});
