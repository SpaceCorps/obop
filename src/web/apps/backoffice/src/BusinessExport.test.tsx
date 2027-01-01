// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { BusinessExport } from "./BusinessExport.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const session = "personal-bearer";
const response = (value: object) =>
  new Response(JSON.stringify({ value, denied: [] }), {
    headers: { "content-type": "application/json" },
  });

it("keeps the export out of the account security screen without the direct role", async () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  vi.stubGlobal("fetch", async () => new Response("{}", { status: 403 }));
  await act(async () => root.render(<BusinessExport token={session} />));
  expect(box.childElementCount).toBe(0);
  act(() => root.unmount());
});

it("retries the same job after a failed download and sends credentials only in the header", async () => {
  const box = document.createElement("div");
  const root = createRoot(box);
  const started = { state: "ready", id: "archive", bytes: 3, sha256: "expected", chunks: 2 };
  const requests: string[] = [];
  let interrupted = false;
  const anchor = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  const makeUrl = vi.fn(() => "blob:export");
  vi.stubGlobal("URL", { createObjectURL: makeUrl, revokeObjectURL: vi.fn() });
  vi.stubGlobal("fetch", async (path: string, init: RequestInit) => {
    const body = String(init.body);
    expect(body).not.toContain(session);
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer " + session);
    path = path.split("?")[0]!;
    requests.push(path);
    if (path.endsWith("status"))
      return response(body.includes("archive") ? started : { id: "export_owner" });
    if (path.endsWith("export")) return response(started);
    if (!interrupted) {
      interrupted = true;
      return new Response(JSON.stringify({ error: "connection lost" }), { status: 400 });
    }
    const { part } = JSON.parse(body);
    return response({ ...started, data: part === 0 ? "YQ==" : "YmM=" });
  });
  await act(async () => root.render(<BusinessExport token={session} />));
  expect(box.textContent).toContain("Export business");
  const click = async () => {
    await act(async () => box.querySelector("button")?.click());
  };
  await click();
  expect(box.textContent).toContain("Retry download");
  expect(anchor).not.toHaveBeenCalled();
  await click();
  expect(requests.filter((r) => r.endsWith("/export"))).toHaveLength(1);
  expect(anchor).toHaveBeenCalledOnce();
  expect(makeUrl).toHaveBeenCalledWith(expect.objectContaining({ size: 3 }));
  expect(box.textContent).toContain("expected");
  act(() => root.unmount());
});
