// @vitest-environment jsdom
// The overviews of Website and eCommerce say when nobody can see the pages or the shop (U019): an
// administrator is told how to turn the public site on, others to ask one.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import { meta, type ModuleMeta } from "./api.ts";
import { AppOverview } from "./AppOverview.tsx";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
/** `public_site` of the next `/api/meta`. */
let publicSite: boolean;

const appOf = (id: string): App => {
  const module: ModuleMeta = { id, name: id, models: [] };
  return { id, name: id, color: "#000", module };
};
const customize = appOf("customize");

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "EUR" });
  publicSite = false;
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async (url: string) =>
        new Response(
          JSON.stringify(
            String(url).includes("/api/meta")
              ? { modules: [], public_site: publicSite }
              : { value: { groups: [], rows: [], total: 0 } },
          ),
        ),
    ),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

async function overview(id: string, admin: boolean): Promise<string> {
  await meta("t");
  const app = appOf(id);
  const apps = admin ? [app, customize] : [app];
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[app.module]}
        apps={apps}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <AppOverview app={app} route={{ app: id } as never} go={() => {}} />
      </DataProvider>,
    );
  });
  await act(async () => {});
  return container.textContent ?? "";
}

const OFF = "The public site is off: nobody can see your pages or your shop yet";

describe("an overview of an app with a public site", () => {
  it("tells an administrator how to turn it on", async () => {
    for (const id of ["website", "ecommerce"]) {
      const text = await overview(id, true);
      expect(text).toContain(OFF);
      expect(text).toContain("--public-site");
      expect(text).toContain("OBOP_PUBLIC_SITE=1");
    }
  });

  it("tells anyone else to ask an administrator", async () => {
    const text = await overview("website", false);
    expect(text).toContain(OFF);
    expect(text).toContain("Ask your administrator to turn it on.");
    expect(text).not.toContain("OBOP_PUBLIC_SITE");
  });

  it("says nothing while the site is on, and nothing in another app", async () => {
    expect(await overview("crm", true)).not.toContain(OFF);
    publicSite = true;
    expect(await overview("website", true)).not.toContain(OFF);
  });
});
