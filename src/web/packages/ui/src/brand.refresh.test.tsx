// @vitest-environment jsdom
// A brand saved while the page is open is drawn without a load of the page (U039).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { pageBrand, refreshPageBrand, usePageBrand } from "./brand.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const served = (head: string) =>
  new Response(
    `<!doctype html><html><head><meta charset="utf-8">${head}</head><body></body></html>`,
    {
      headers: { "content-type": "text/html; charset=utf-8" },
    },
  );
const BRANDED = `<meta name="obop-brand" content='{"name":"Acme","slug":"acme","v":"abc1"}'>
<title>Acme</title><link rel="icon" href="/api/brand/logo.svg?v=abc1" type="image/svg+xml">`;
const PLAIN = `<title>obop</title><link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">`;

function Name() {
  return <b>{usePageBrand()?.name ?? "none"}</b>;
}

afterEach(() => {
  vi.unstubAllGlobals();
  document.head.innerHTML = "";
});

const icons = () =>
  [...document.querySelectorAll('link[rel="icon"], link[rel="apple-touch-icon"]')].map((l) =>
    l.getAttribute("href"),
  );

it("takes the brand, the title and the tab icon the server writes now, and says so", async () => {
  document.head.innerHTML = PLAIN;
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  await act(async () => root.render(<Name />));
  expect(host.textContent).toBe("none");

  const get = vi.fn(async (_url: string) => served(BRANDED));
  vi.stubGlobal("fetch", get);
  await act(() => refreshPageBrand());
  expect(get.mock.calls[0]![0]).toBe(document.location.pathname);
  expect(host.textContent).toBe("Acme");
  expect(pageBrand()?.slug).toBe("acme");
  expect(document.title).toBe("Acme");
  expect(icons()).toEqual(["/api/brand/logo.svg?v=abc1"]);

  // Removed: the server writes no brand tag and the product's own icons.
  vi.stubGlobal("fetch", async () => served(PLAIN));
  await act(() => refreshPageBrand());
  expect(host.textContent).toBe("none");
  expect(document.title).toBe("obop");
  expect(icons()).toEqual(["/favicon.svg", "/apple-touch-icon.png"]);

  // A page that cannot be read changes nothing.
  vi.stubGlobal("fetch", async () => new Response("{}", { status: 404 }));
  await act(() => refreshPageBrand());
  expect(icons()).toEqual(["/favicon.svg", "/apple-touch-icon.png"]);
  await act(async () => root.unmount());
  host.remove();
});

it("leaves a title that names the page to the app that writes it", async () => {
  document.head.innerHTML = BRANDED;
  // What the back office's own title effect wrote: it does not write it again when only the logo
  // or a message changed, so a refresh must not take the page's name away.
  document.title = "Identity · Customize · Acme";
  vi.stubGlobal("fetch", async () => served(BRANDED.replace("abc1", "def2")));
  await act(() => refreshPageBrand());
  expect(pageBrand()?.v).toBe("def2");
  expect(document.title).toBe("Identity · Customize · Acme");
});
