// @vitest-environment jsdom
// A new leave request starts on the person's own employee record, also after a lookup that failed.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import type { ModelPageProps } from "../../extensions.ts";

const search = vi.hoisted(() => vi.fn<(...args: unknown[]) => Promise<unknown>>());
vi.mock("../../api.ts", async (original) => ({ ...(await original<object>()), search }));
const data = vi.hoisted(() => ({ token: "", mutations: 0 }));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
// The generic page asks for these values each time it opens a new record.
let newValues: () => unknown = () => undefined;
vi.mock("../../ModelPage.tsx", () => ({
  ModelPage: (p: { takeNewDefaults: () => unknown }) => {
    newValues = p.takeNewDefaults;
    return null;
  },
}));
const { LeavePage, setSignedInUser } = await import("./LeavePage.tsx");
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const page = (...rows: object[]) => ({ rows, total: rows.length, denied: [] });
const down = { error: "Could not reach the server", status: 0 };
const props = {
  app: { module: { models: [{ name: "hr_employee", fields: [{ name: "user" }] }] } },
} as unknown as ModelPageProps;

let root: Root;
const draw = () => act(async () => root.render(<LeavePage {...props} />));
const visitAgain = async () => {
  act(() => root.unmount());
  root = createRoot(document.createElement("div"));
  await draw();
};

let session = 0;
beforeEach(() => {
  // What is remembered of a person is kept per session and user: each test signs in anew.
  session++;
  data.token = `leave-${String(session).padStart(8, "0")}`;
  data.mutations = 0;
  setSignedInUser(`eve${session}`);
  search.mockReset().mockResolvedValue(page({ id: "e1" }));
  root = createRoot(document.createElement("div"));
});
afterEach(() => act(() => root.unmount()));

it("starts on the person's own record, asked for once", async () => {
  await draw();
  expect(newValues()).toEqual({ employee_id: "e1" });
  await visitAgain();
  expect(newValues()).toEqual({ employee_id: "e1" });
  expect(search).toHaveBeenCalledTimes(1);
});

it("starts without one when the lookup failed, and on the record at the next visit", async () => {
  search.mockResolvedValueOnce(down);
  await draw();
  expect(newValues()).toBeNull();
  await visitAgain();
  expect(newValues()).toEqual({ employee_id: "e1" });
});

it("knows the person again without a new visit when the connection is back", async () => {
  search.mockResolvedValueOnce(down);
  await draw();
  data.mutations++;
  await draw();
  expect(newValues()).toEqual({ employee_id: "e1" });
});

it("starts without one for a person who is not linked, until HR links them", async () => {
  search.mockResolvedValueOnce(page());
  await draw();
  expect(newValues()).toBeNull();
  await visitAgain();
  expect(newValues()).toEqual({ employee_id: "e1" });
});

it("does not start the next person's request on the record of the one before", async () => {
  await draw();
  search.mockResolvedValue(down);
  data.token = `next-${data.token}-b`;
  setSignedInUser(`bob${session}`);
  await draw();
  expect(newValues()).toBeNull();
});
