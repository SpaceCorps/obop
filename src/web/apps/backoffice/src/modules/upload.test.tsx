// @vitest-environment jsdom
// Installing an uploaded package (U093): the message and the plan name it by its own name, the
// upload box is empty again afterwards, and the message leads to the new app.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type ToastAction } from "@obop/ui";
import { UploadArea } from "./UploadArea.tsx";
import { ModulesPage } from "./ModulesPage.tsx";
import { useModulesView } from "./view.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const step = {
  id: "equip",
  name: "Equipment",
  version: "0.1.0",
  action: "install",
  from_version: null,
  license: "Apache-2.0",
  license_kind: "permissive",
  reason: "",
  requested: true,
  source: "upload",
  requires_core: "*",
  author: "",
  summary: "",
  dependencies: [],
};
const installedRow = {
  id: "equip",
  name: "Equipment",
  version: "0.1.0",
  source: "upload",
  contents: {
    models: [{ name: "equip_item", description: "An item", actions: [] }],
    groups: [],
    approval_steps: [],
    data_classes: {},
    fields: 1,
    personal_data_fields: 0,
  },
};

let installed: unknown[];
let container: HTMLDivElement;
let root: Root;
const notify = vi.fn<(text: string, tone?: string, opts?: { action?: ToastAction }) => void>();

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  installed = [];
  notify.mockReset();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const ok = (value: unknown) => Response.json({ value, denied: [] });
      if (url.includes("module/list")) return ok(installed);
      if (url.includes("marketplace_listing/list")) return ok([]);
      if (url.includes("not_loaded")) return ok({ not_loaded: [] });
      if (url.includes("module_plan/preview"))
        return ok({ ok: true, root: "equip", core_version: "0.2.1", steps: [step] });
      if (url.includes("module/install")) {
        installed = [installedRow];
        return ok({});
      }
      return ok([]);
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

function Harness() {
  const view = useModulesView({
    token: "t",
    enabled: true,
    meta: [],
    route: { tab: "marketplace", id: "", panel: "" } as never,
    go: () => {},
    notify,
    onChanged: () => {},
  });
  return <ModulesPage view={view} guideHref="#/guide" goBuild={() => {}} />;
}

const settle = async (ms = 0) => act(async () => new Promise((r) => setTimeout(r, ms)));
const button = (name: string, within: ParentNode = document.body) =>
  [...within.querySelectorAll("button")].find((b) => b.textContent?.trim() === name)!;

describe("installing an uploaded package", () => {
  it("names it, empties the upload box and links to the app", async () => {
    await act(async () => root.render(<Harness />));
    await settle();
    await act(async () => button("Paste the text instead").click());
    const box = container.querySelector("textarea")!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
      set.call(box, '[module]\nid = "equip"\n');
      box.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await settle(400);
    await settle();
    const check = container.querySelector(".mods-check")!;
    expect(check.querySelector(".plan-head strong")?.textContent).toBe("Equipment");

    await act(async () => button("Install", check).click());
    await settle();
    const dialog = document.body.querySelector("[role=dialog]")!;
    await act(async () => button("Install", dialog).click());
    await settle();
    await settle();

    expect(notify).toHaveBeenCalledWith("Installed Equipment", "ok", {
      action: { label: "Open Equipment", href: "#/equip" },
    });
    expect(container.querySelector(".mods-check")!.textContent).toBe("");
    expect(container.querySelector("textarea")).toBeNull();
  });
});

it("adds only the root migration to the editable draft and rechecks it before installation", async () => {
  const migration =
    '[[migration]]\nfrom = "=0.1.0"\nop = "rename_field"\nmodel = "equip_item"\nfield = "created_at"\nto = "recorded_at"';
  const draft = '[module]\nid = "equip"\n';
  const seen: string[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    expect(url).toContain("module_plan/preview");
    const { manifest } = JSON.parse(String(init.body));
    seen.push(manifest);
    const ok = manifest.includes(migration);
    return Response.json({
      value: {
        root: "equip",
        ok,
        core_version: "0.2.1",
        steps: [
          { ...step, id: "dependency", suggested_migrations: ["unrelated"] },
          { ...step, action: "upgrade", suggested_migrations: ok ? [] : [migration] },
        ],
        blockers: ok ? [] : [{ module: "equip", kind: "data", message: migration }],
      },
      denied: [],
    });
  });
  const install = vi.fn();
  await act(async () =>
    root.render(<UploadArea token="t" nameOf={(s) => s} onBuild={() => {}} onInstall={install} />),
  );
  await act(async () => button("Paste the text instead").click());
  const box = container.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box, draft);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle(400);
  expect(button("Install").disabled).toBe(true);
  await act(async () => button("Add suggested migrations to draft").click());
  expect(box.value).toBe(draft + "\n" + migration + "\n");
  await settle(400);
  expect(seen).toEqual([draft, box.value]);
  expect(button("Install").disabled).toBe(false);
  expect(install).not.toHaveBeenCalled();
});
