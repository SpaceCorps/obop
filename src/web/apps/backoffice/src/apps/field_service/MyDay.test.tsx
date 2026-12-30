// @vitest-environment jsdom
// My day after a request that failed: a failed lookup of the technician is not "no employee" and
// does not show everybody's jobs, and jobs that could not be read are not "no jobs".
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { App } from "../../Chrome.tsx";

type Query = { filter: { field: string; value: unknown }[] };
const server = vi.hoisted(() => ({
  employee: vi.fn<(token: string, query: Query) => unknown>(),
  jobs: vi.fn<(token: string, query: Query) => unknown>(),
  today: "2026-12-29",
}));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  search: async (token: string, model: string, query: Query) =>
    model === "hr_employee" ? server.employee(token, query) : server.jobs(token, query),
}));
vi.mock("../../format.ts", async (original) => ({
  ...(await original<object>()),
  companyDay: () => server.today,
}));
const data = vi.hoisted(() => ({
  token: "",
  mutations: 0,
  models: new Map([["field_service_job", { model: { fields: [], actions: [] } }]]),
  linkTo: () => "#/x",
  refText: (_model: string, id: string) => id,
  notify: vi.fn<(text: string, tone?: string) => void>(),
  run: vi.fn<(id: string, body?: object) => Promise<unknown>>(),
  refreshAll: vi.fn<() => void>(),
}));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
const { MyDay } = await import("./MyDay.tsx");
const { myEmployee, setSignedInUser } = await import("../hr/LeavePage.tsx");
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const page = (...rows: object[]) => ({ rows, total: rows.length, denied: [] });
const down = { error: "Could not reach the server", status: 0 };
const mine = { id: "j1", name: "Replace pump", state: "scheduled", technician_id: "e1" };
const other = { id: "j2", name: "Paint fence", state: "scheduled", technician_id: "e2" };
const NOT_LINKED = "not linked to an employee";
const LOADING = '[aria-busy="true"]';

/** The server holds one job of the technician e1 and one of somebody else. */
const jobsOf = (_token: string, q: Query) => {
  const who = q.filter.find((f) => f.field === "technician_id")?.value;
  return page(...[mine, other].filter((j) => !who || j.technician_id === who));
};
/** An answer that arrives when the test says so. */
function later() {
  let send!: (r: unknown) => void;
  const answer = new Promise<unknown>((r) => (send = r));
  return { answer, send: (r: unknown) => act(async () => send(r)) };
}

let root: Root;
let host: HTMLDivElement;
const app = { id: "field_service" } as App;
const draw = () => act(async () => root.render(<MyDay app={app} />));
/** Any write, coming back to the window, or a connection that is back: all of it is read again. */
const readAgain = () => {
  data.mutations++;
  return draw();
};
/** Goes to another page and back. */
const visitAgain = async () => {
  act(() => root.unmount());
  root = createRoot(host);
  await draw();
};
const text = () => host.textContent ?? "";
const alert = () => host.querySelector('[role="alert"]');
const button = (name: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
const click = (name: string) =>
  act(async () => {
    button(name)!.focus();
    button(name)!.click();
  });

let session = 0;
beforeEach(() => {
  // What is remembered of a person is kept per session and user: each test signs in anew.
  session++;
  data.token = `session-${String(session).padStart(8, "0")}`;
  setSignedInUser(`ann${session}`);
  data.mutations = 0;
  server.today = "2026-12-29";
  server.employee.mockReset().mockReturnValue(page({ id: "e1" }));
  server.jobs.mockReset().mockImplementation(jobsOf);
  data.notify.mockReset();
  data.run.mockReset();
  data.refreshAll.mockReset().mockImplementation(() => void readAgain());
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("who the technician is", () => {
  it("shows a linked technician their own jobs, and asks who they are once", async () => {
    await draw();
    expect(text()).toContain("Replace pump");
    expect(text()).not.toContain("Paint fence");
    expect(text()).toContain("Mine");
    await readAgain();
    await visitAgain();
    expect(text()).toContain("Replace pump");
    expect(server.employee).toHaveBeenCalledTimes(1);
  });

  it("says that a lookup failed, and shows nobody else's jobs", async () => {
    server.employee.mockReturnValue(down);
    await draw();
    expect(alert()?.textContent).toContain("Could not load records");
    expect(text()).not.toContain(NOT_LINKED);
    expect(text()).not.toContain("Paint fence");
    expect(text()).not.toContain("No jobs");
    expect(host.querySelector(LOADING)).toBeNull();
    expect(server.jobs).not.toHaveBeenCalled();
  });

  it("asks again on the next visit after a failed lookup", async () => {
    server.employee.mockReturnValueOnce(down);
    await draw();
    await visitAgain();
    expect(alert()).toBeNull();
    expect(text()).toContain("Replace pump");
    expect(text()).not.toContain("Paint fence");
  });

  it("recovers by itself when the connection is back", async () => {
    server.employee.mockReturnValueOnce(down);
    await draw();
    await readAgain();
    expect(alert()).toBeNull();
    expect(text()).toContain("Mine");
    expect(text()).toContain("Replace pump");
    expect(text()).not.toContain("Paint fence");
  });

  it("tries again with the button, and the focus goes to the heading", async () => {
    server.employee.mockReturnValue(down);
    await draw();
    const answer = later();
    server.employee.mockReturnValue(answer.answer);
    await click("Try again");
    expect(alert()).toBeNull();
    expect(host.querySelector(LOADING)).not.toBeNull();
    expect(document.activeElement?.textContent).toBe("My day");
    // It fails once more: said again, as a new alert.
    await answer.send(down);
    expect(alert()).not.toBeNull();
    server.employee.mockReturnValue(page({ id: "e1" }));
    await click("Try again");
    expect(text()).toContain("Replace pump");
    expect(document.activeElement?.textContent).toBe("My day");
  });

  it("says that a person is not linked only when the server said so, and notices a link made later", async () => {
    server.employee.mockReturnValue(page());
    await draw();
    expect(text()).toContain(NOT_LINKED);
    expect(text()).toContain("Paint fence");
    server.employee.mockReturnValue(page({ id: "e1" }));
    await visitAgain();
    expect(text()).not.toContain(NOT_LINKED);
    expect(text()).toContain("Replace pump");
    expect(text()).not.toContain("Paint fence");
  });

  it("keeps the list of a person who is not linked when asking again fails", async () => {
    server.employee.mockReturnValue(page());
    await draw();
    server.employee.mockReturnValue(down);
    await readAgain();
    expect(text()).toContain(NOT_LINKED);
    expect(text()).toContain("Paint fence");
    expect(alert()).toBeNull();
  });

  it("shows everyone's jobs, named so, to a person who may not see the employees", async () => {
    server.employee.mockReturnValue({ error: "not found", status: 404 });
    await draw();
    expect(host.querySelector("header")?.textContent).toContain("Everyone");
    expect(host.querySelector('[role="radiogroup"]')).toBeNull();
    expect(text()).toContain("Paint fence");
    expect(text()).not.toContain(NOT_LINKED);
    expect(alert()).toBeNull();
  });

  it("shares one request between two that ask at the same time, also when it fails", async () => {
    server.employee.mockReturnValueOnce(down);
    const [a, b] = await Promise.all([myEmployee(data.token), myEmployee(data.token)]);
    expect(server.employee).toHaveBeenCalledTimes(1);
    expect(a).toEqual({ is: "failed", error: down.error });
    expect(b).toEqual(a);
    expect(await myEmployee(data.token)).toEqual({ is: "one", id: "e1" });
    expect(server.employee).toHaveBeenCalledTimes(2);
  });

  it("keeps the answers of two users apart", async () => {
    const [ann, bob] = [`ann${session}`, `bob${session}`];
    const slow = later();
    server.employee.mockImplementation((_, q) =>
      q.filter[0]!.value === ann ? page({ id: "e1" }) : slow.answer,
    );
    await myEmployee(data.token);
    setSignedInUser(bob);
    const asked = myEmployee(data.token);
    setSignedInUser(ann);
    await slow.send(down);
    expect(await asked).toEqual({ is: "failed", error: down.error });
    expect(await myEmployee(data.token)).toEqual({ is: "one", id: "e1" });
    expect(server.employee).toHaveBeenCalledTimes(2);
  });

  it("shows the next person nothing of the one before, nor an answer that comes late", async () => {
    await draw();
    expect(text()).toContain("Replace pump");
    // The first person's list is being read again when somebody else signs in.
    const late = later();
    const next = later();
    server.jobs.mockReturnValue(late.answer);
    await readAgain();
    server.employee.mockReturnValue(next.answer);
    data.token = `next-${data.token}-b`;
    setSignedInUser(`bob${session}`);
    await draw();
    expect(text()).not.toContain("Replace pump");
    expect(text()).not.toContain("Mine");
    await late.send(page(mine));
    expect(text()).not.toContain("Replace pump");
    server.jobs.mockImplementation(jobsOf);
    await next.send(page({ id: "e2" }));
    expect(text()).toContain("Paint fence");
    expect(text()).not.toContain("Replace pump");
  });
});

describe("the jobs", () => {
  it("shows only the error when they could not be loaded, then the jobs", async () => {
    server.jobs.mockReturnValue(down);
    await draw();
    expect(alert()?.textContent).toContain("Could not load records");
    expect(text()).not.toContain("No jobs");
    expect(host.querySelector(LOADING)).toBeNull();
    server.jobs.mockImplementation(jobsOf);
    await click("Try again");
    expect(alert()).toBeNull();
    expect(text()).toContain("Replace pump");
    expect(document.activeElement?.textContent).toBe("My day");
  });

  it("does not say that it shows every job when it shows none", async () => {
    server.employee.mockReturnValue(page());
    server.jobs.mockReturnValue(down);
    await draw();
    expect(alert()).not.toBeNull();
    expect(text()).not.toContain(NOT_LINKED);
  });

  it("still says that there are no jobs when there are none", async () => {
    server.jobs.mockReturnValue(page());
    await draw();
    expect(text()).toContain("No jobs for you today");
    expect(alert()).toBeNull();
  });

  it("does not say that there are no jobs when an empty list could not be read again", async () => {
    server.jobs.mockReturnValue(page());
    await draw();
    server.jobs.mockReturnValue(down);
    await readAgain();
    expect(alert()).not.toBeNull();
    expect(text()).not.toContain("No jobs");
  });

  it("keeps the list with the error when reading it again fails", async () => {
    await draw();
    server.jobs.mockReturnValue(down);
    await readAgain();
    expect(alert()).not.toBeNull();
    expect(text()).toContain("Replace pump");
    server.jobs.mockImplementation(jobsOf);
    await readAgain();
    expect(alert()).toBeNull();
    expect(text()).toContain("Replace pump");
  });

  it("offers the next step after an action, also when the list could not be read again", async () => {
    await draw();
    server.jobs.mockReturnValue(down);
    data.run.mockImplementation(async () => {
      await readAgain();
      return { kind: "ok", value: { id: "j1", state: "en_route" } };
    });
    await click("On my way");
    expect(data.run).toHaveBeenLastCalledWith("field_service_job.depart", { id: "j1" });
    expect(alert()).not.toBeNull();
    expect(button("On my way")).toBeUndefined();
    await click("Start work");
    expect(data.run).toHaveBeenLastCalledWith("field_service_job.start", { id: "j1" });
  });

  it("keeps the step when the server refused the action", async () => {
    await draw();
    data.run.mockResolvedValue({ kind: "error", status: 400, message: "no" });
    await click("On my way");
    expect(button("On my way")?.disabled).toBe(false);
  });

  it("does not leave the other list on the screen between Mine and Everyone", async () => {
    await draw();
    const all = later();
    server.jobs.mockReturnValue(all.answer);
    await click("Everyone");
    expect(text()).not.toContain("Replace pump");
    expect(host.querySelector(LOADING)).not.toBeNull();
    await all.send(down);
    expect(alert()).not.toBeNull();
    expect(text()).not.toContain("Replace pump");

    server.jobs.mockImplementation(jobsOf);
    await click("Try again");
    expect(text()).toContain("Paint fence");
    server.jobs.mockReturnValue(down);
    await click("Mine");
    expect(alert()).not.toBeNull();
    expect(text()).not.toContain("Paint fence");
  });

  it("does not show yesterday's list as today's", async () => {
    await draw();
    server.today = "2026-12-30";
    server.jobs.mockReturnValue(down);
    await readAgain();
    expect(alert()).not.toBeNull();
    expect(text()).not.toContain("Replace pump");
  });
});
