// @vitest-environment jsdom
// The File storage page (D113), mounted for real over a stand-in for the data layer: what it shows,
// the warning before a Drive is chosen, and the move that repeats until nothing is left.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { Reply } from "../api.ts";
import { FileStorage } from "./FileStorage.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const world = vi.hoisted(() => ({
  rows: [] as Record<string, unknown>[],
  run: vi.fn(),
  confirm: vi.fn(),
  reload: vi.fn(),
}));
vi.mock("../data.tsx", () => ({
  useData: () => ({ run: world.run, confirm: world.confirm }),
  useRows: () => ({ rows: world.rows, loaded: true, reload: world.reload }),
}));

const place = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: id === "obop" ? "obop" : id === "google_drive" ? "Google Drive" : "Our bucket",
  kind: id === "obop" ? "obop" : id === "google_drive" ? "google_drive" : "s3",
  state: "ready",
  detail: "",
  in_use: false,
  older_files: false,
  ...extra,
});
const ok = (value: unknown): Reply => ({ kind: "ok", value }) as Reply;

let container: HTMLDivElement;
let root: Root;
const goDrive = vi.fn();
const onConnectS3 = vi.fn();

const show = () =>
  act(async () => root.render(<FileStorage goDrive={goDrive} onConnectS3={onConnectS3} />));
const card = (name: string) =>
  [...container.querySelectorAll("li")].find((l) => l.querySelector("h3")?.textContent === name)!;
const button = (within: Element, name: string) =>
  [...within.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
const press = (within: Element, name: string) => {
  const b = button(within, name);
  expect(b, name).toBeTruthy();
  return act(async () => b!.click());
};

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  for (const f of [world.run, world.confirm, world.reload, goDrive, onConnectS3]) f.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

it("says who can read the files before a Drive is chosen, and does nothing on Cancel", async () => {
  world.rows = [place("obop", { in_use: true }), place("google_drive")];
  await show();
  expect(card("obop").textContent).toContain("In use");
  expect(button(card("obop"), "Move older files here")).toBeUndefined();
  world.confirm.mockResolvedValueOnce(false);
  await press(card("Google Drive"), "Keep files here");
  expect(world.confirm.mock.calls[0]![0]).toContain("can read every file uploaded to obop");
  expect(world.run).not.toHaveBeenCalled();

  world.confirm.mockResolvedValueOnce(true);
  world.run.mockResolvedValueOnce(ok({}));
  await press(card("Google Drive"), "Keep files here");
  expect(world.run).toHaveBeenCalledWith("file_place.use", { id: "google_drive" });
  expect(container.textContent).toContain("New files are now kept in Google Drive.");
});

it("moves until nothing is left and adds up what was moved", async () => {
  world.rows = [place("obop", { older_files: true }), place("google_drive", { in_use: true })];
  await show();
  world.run
    .mockResolvedValueOnce(ok({ moved: 40, left: 2 }))
    .mockResolvedValueOnce(ok({ moved: 2, left: 0 }));
  await press(card("Google Drive"), "Move older files here");
  expect(world.run).toHaveBeenCalledTimes(2);
  expect(container.textContent).toContain("Files moved: 42.");
});

it("shows why a move stopped and does not go on", async () => {
  world.rows = [place("obop"), place("s1", { in_use: true })];
  await show();
  world.run.mockResolvedValueOnce({ kind: "error", message: "the bucket is full" } as Reply);
  await press(card("Our bucket"), "Move older files here");
  expect(world.run).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("the bucket is full");
});

it("a place that is not connected can be set up but not chosen", async () => {
  world.rows = [
    place("obop"),
    place("google_drive", { state: "not_connected" }),
    place("s1", { state: "error", in_use: true }),
  ];
  await show();
  expect(button(card("Google Drive"), "Keep files here")).toBeUndefined();
  await press(card("Google Drive"), "Set up");
  expect(goDrive).toHaveBeenCalled();
  expect(card("Our bucket").textContent).toContain("Uploads fail");
  await press(container, "Connect an S3 bucket");
  expect(onConnectS3).toHaveBeenCalled();
});
