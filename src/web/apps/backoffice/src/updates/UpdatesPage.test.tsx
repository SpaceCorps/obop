// @vitest-environment jsdom
// Customize > Updates: opening the page asks the release feed nothing, only "Check for updates"
// does (D63, U027), and the update by hand has one box per command, with the words outside it
// (U043).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { call } from "../api.ts";
import { UpdatesPage } from "./UpdatesPage.tsx";
import type { InstanceUpdate } from "./types.ts";

vi.mock("../api.ts", async (original) => ({
  ...(await original<typeof import("../api.ts")>()),
  call: vi.fn(),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const value: InstanceUpdate = {
  mode: "self_hosted",
  current_version: "0.2.4",
  latest_version: "0.2.5",
  update_available: true,
  feed: "https://example.test/api/releases",
  feed_error: null,
  checked_at: 1_800_000_000,
  releases: [
    {
      version: "0.2.5",
      published_at: 1_800_000_000,
      notes: "Fixes.",
      image: "example/obop:0.2.5",
      min_from: "",
      newer: true,
      installable: true,
      blockers: [],
      warnings: [],
      modules: [],
    },
  ],
  dropped: [],
  instructions: [
    { id: "backup", text: "Back up the database:", commands: ["obop backup --out ./backups"] },
    { id: "image", text: "Fetch the new image:", commands: ["docker pull example/obop:0.2.5"] },
    { id: "restart", text: "Restart.", commands: [] },
    {
      id: "migrate",
      text: "Apply the schema steps.",
      commands: [
        "obop migrate plan",
        "obop migrate rehearse --from FILE --out RECEIPT",
        "obop migrate run --backup FILE --rehearsal RECEIPT --disk-ok",
      ],
    },
    { id: "check", text: "Check:", commands: ["obop update check"] },
    { id: "back", text: "To go back.", commands: [] },
  ],
  backup_dir: null,
  state: "idle",
  kind: "",
  target_version: "",
  from_version: "",
  phase: "",
  error: "",
  backup: "",
  started_at: 0,
  started_by: "",
  finished_at: 0,
  can_rollback: false,
};

/** The page, opened, with every command answering `answer`. */
async function opened(answer: InstanceUpdate) {
  vi.mocked(call).mockResolvedValue({ kind: "ok", value: answer, denied: [] });
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  await act(async () => {
    root.render(<UpdatesPage token="t" notify={() => {}} />);
    await new Promise((done) => setTimeout(done, 0));
  });
  return {
    container,
    close: () => {
      act(() => root.unmount());
      container.remove();
    },
  };
}

const commands = () => vi.mocked(call).mock.calls.map((c) => c[1]);

describe("opening the page", () => {
  it("shows what is known and leaves the feed alone until asked", async () => {
    vi.mocked(call).mockClear();
    const page = await opened({
      ...value,
      checked_at: 0,
      latest_version: null,
      update_available: false,
      releases: [],
    });
    expect(commands()).toEqual(["instance_update.status"]);
    expect(page.container.querySelector(".upd-version")?.textContent).toBe("Not checked yet");
    const check = [...page.container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Check for updates",
    )!;
    vi.mocked(call).mockResolvedValue({ kind: "ok", value, denied: [] });
    await act(async () => {
      check.click();
      await new Promise((done) => setTimeout(done, 0));
    });
    expect(commands()).toEqual(["instance_update.status", "instance_update.check"]);
    expect(page.container.querySelector(".upd-version")?.textContent).toBe(
      "Version 0.2.5 is available",
    );
    page.close();
  });
});

it("distinguishes an empty feed from a current installation", async () => {
  const page = await opened({
    ...value,
    update_available: false,
    latest_version: null,
    releases: [],
  });
  expect(page.container.textContent).toContain("No releases are published in this feed.");
  expect(page.container.textContent).not.toContain("You are up to date");
  page.close();
});

describe("a check that failed", () => {
  it("is shown again later with the time it was tried", async () => {
    const page = await opened({
      ...value,
      feed_error: "the feed did not answer",
      update_available: false,
      latest_version: null,
      releases: [],
    });
    const notice = [...page.container.querySelectorAll("*")]
      .filter((e) => e.textContent?.includes("the feed did not answer"))
      .at(-1)!;
    expect(notice.textContent).toContain("2027");
    page.close();
  });
});

describe("the update by hand", () => {
  it("has a box for each command and keeps the words outside", async () => {
    const page = await opened(value);
    const boxes = [...page.container.querySelectorAll(".upd-cmd code")].map((c) => c.textContent);
    expect(boxes).toEqual(value.instructions.flatMap((s) => s.commands));
    const steps = [...page.container.querySelectorAll(".upd-steps > li")];
    expect(steps).toHaveLength(5);
    expect(steps[3]!.textContent).toContain("FILE is the backup of step 1");
    expect(page.container.textContent).toContain("To go back, restart on the previous image.");
    page.close();
  });
});
