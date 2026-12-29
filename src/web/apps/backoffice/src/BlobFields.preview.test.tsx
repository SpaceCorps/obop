// @vitest-environment jsdom
// The PDF shown on a record. The browser's viewer would name a blob URL by its random id, so the
// embedded one comes without its toolbar; "Open full size" opens the whole viewer.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { FilePreview } from "./BlobFields.tsx";
import { DataProvider } from "./data.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () => new Response("%PDF-1.7 ", { headers: { "content-type": "application/pdf" } }),
    ),
  );
  URL.createObjectURL = vi.fn(() => "blob:http://localhost/0a413b03") as typeof URL.createObjectURL;
  URL.revokeObjectURL = vi.fn();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("the preview of a PDF", () => {
  it("leaves the toolbar, which would show the random id, to the full-size viewer", async () => {
    await act(async () =>
      root.render(
        <DataProvider
          token="t"
          modules={[]}
          apps={[]}
          notify={() => {}}
          confirm={async () => true}
          linkFor={() => null}
        >
          <FilePreview id="f1" title="File" />
        </DataProvider>,
      ),
    );
    for (let i = 0; i < 20 && !container.querySelector("object"); i++)
      await act(async () => new Promise((done) => setTimeout(done, 0)));
    expect(container.querySelector("object")!.getAttribute("data")).toBe(
      "blob:http://localhost/0a413b03#toolbar=0&navpanes=0",
    );
    const open = container.querySelector("a.filepreview-open")!;
    expect(open.getAttribute("href")).toBe("blob:http://localhost/0a413b03");
  });
});
