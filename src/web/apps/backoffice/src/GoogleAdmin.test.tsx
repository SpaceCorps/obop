// @vitest-environment jsdom
// The set-up and change form of Sign in with Google (D125), mounted for real with a fake `fetch`: the
// way to Google's pages at the top of the form, and the redirect address the steps point to.
// Every id here is invented.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { GoogleSignInSection } from "./GoogleAdmin.tsx";
import type { Notify } from "./SecurityAccount.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const CLIENT = "123456-example.apps.googleusercontent.com";

let container: HTMLDivElement;
let root: Root;
/** The stored client, or none. */
let stored: boolean;

const json = (value: unknown) =>
  new Response(JSON.stringify(value), {
    status: 200,
    headers: { "content-type": "application/json" },
  });

const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]')!;
const click = async (name: string) => {
  const b = [...document.body.querySelectorAll("button")].find(
    (x) => x.textContent?.trim() === name,
  );
  expect(b, name).toBeTruthy();
  await act(async () => {
    b!.click();
    await new Promise((done) => setTimeout(done, 0));
  });
};
/** Every link of the open form, as a screen reader names it, and where it goes. */
const links = () =>
  [...dialog().querySelectorAll("a")].map((a) => ({
    name: a.textContent,
    href: a.getAttribute("href"),
    target: a.getAttribute("target"),
    rel: a.getAttribute("rel"),
  }));
const newTab = (name: string, href: string) => ({
  name: `${name} (opens in a new tab)`,
  href,
  target: "_blank",
  rel: "noopener noreferrer",
});
const PAGES = [
  newTab(
    "Create the OAuth client at Google",
    "https://console.cloud.google.com/auth/clients/create",
  ),
  newTab(
    "Set up the consent screen first, if Google asks",
    "https://console.cloud.google.com/auth/overview",
  ),
];

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  stored = false;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) =>
      String(url).startsWith("/api/google_sign_in/list")
        ? json({
            value: stored
              ? [{ client_id: CLIENT, enabled: true, secret_set: true, allowed_domains: "" }]
              : [],
          })
        : json({ value: {} }),
    ),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root.render(<GoogleSignInSection token="session-token" notify={vi.fn<Notify>()} />);
    await new Promise((done) => setTimeout(done, 0));
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

describe("the form of Sign in with Google", () => {
  it("starts with the pages at Google, in a new tab, and the steps there", async () => {
    await click("Set up Google sign-in");
    expect(links()).toEqual(PAGES);
    // The first is the button of the guide, and the guide is at the top of the form.
    const main = dialog().querySelector("a")!;
    expect(main.className).toBe("btn primary");
    const guide = dialog().querySelector("form")!.firstElementChild!;
    expect(guide.className).toBe("setup-guide");
    expect([...guide.querySelectorAll("ol li")].map((li) => li.textContent)).toEqual([
      "Choose the application type “Web application” and give the client a name.",
      "Add the redirect address below as an authorised redirect URI.",
      "Create the client, then copy the client ID and the client secret into the fields below. Google shows the secret only when it is created.",
    ]);
    // The redirect address the steps point to is under the guide, with its Copy button.
    expect(dialog().querySelector("textarea")!.value).toBe(
      `${location.origin}/api/auth/oidc/callback`,
    );
    expect(dialog().querySelector('button[aria-label="Copy redirect address"]')).toBeTruthy();
  });

  it("has the same way to Google when the client is changed", async () => {
    await act(async () => root.unmount());
    stored = true;
    root = createRoot(container);
    await act(async () => {
      root.render(<GoogleSignInSection token="session-token" notify={vi.fn<Notify>()} />);
      await new Promise((done) => setTimeout(done, 0));
    });
    await click("Change settings");
    expect(dialog().textContent).toContain("Change Google sign-in");
    expect(links()).toEqual(PAGES);
  });
});
