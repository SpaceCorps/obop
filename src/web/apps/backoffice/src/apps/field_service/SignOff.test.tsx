// @vitest-environment jsdom
// The customer's sign-off and the parts they sign for: parts that are still loading or could not be
// loaded are not "no parts", in the dialog and on the printed job report, and Enter twice signs once.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ModelMeta, Row } from "../../api.ts";

const answers = vi.hoisted(() => ({ parts: vi.fn<(...args: unknown[]) => Promise<unknown>>() }));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  call: answers.parts,
}));
const part = {
  model: { name: "field_service_part", plural: "Parts", fields: [], actions: [] },
  module: { id: "field_service" },
};
const data = vi.hoisted(() => ({
  token: "t",
  mutations: 0,
  models: new Map<string, unknown>(),
  refText: (_model: string, id: string) => (id === "x" ? "Boiler pump" : id),
  run: vi.fn<(id: string, body?: object) => Promise<unknown>>(),
  notify: vi.fn<(text: string, tone?: string) => void>(),
}));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
const { JobReport, SignOff } = await import("./JobExtras.tsx");
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const job = {
  id: "j1",
  name: "Replace pump",
  state: "in_progress",
  signature_required: true,
  site_contact_name: "Ann Customer",
} as Row;
const loaded = (...rows: object[]) => ({
  kind: "ok",
  denied: [],
  value: { rows, total: rows.length },
});
const pump = { id: "p1", product_id: "x", quantity: 2, unit_price: 45000 };
const hose = { id: "p2", product_id: "Hose", quantity: 1, unit_price: 1000 };
const failed = { kind: "error", status: 0, message: "Could not reach the server" };
const refused = { kind: "error", status: 400, message: "The job is locked" };

/** An answer that arrives when the test says so. */
function later() {
  let send!: (r: unknown) => void;
  const answer = new Promise<unknown>((r) => (send = r));
  return { answer, send: (r: unknown) => act(async () => send(r)) };
}

const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]')!;
const paper = () => document.querySelector<HTMLElement>(".fs-print")!;
const button = (text: string) =>
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
const nameBox = () => dialog().querySelector("input")!;
const click = (text: string) => act(async () => button(text)!.click());
/** What Enter does in the only text box of the form. */
const enter = () => act(async () => dialog().querySelector("form")!.requestSubmit());
const type = (text: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
      nameBox(),
      text,
    );
    nameBox().dispatchEvent(new Event("input", { bubbles: true }));
  });

let root: Root;
let host: HTMLDivElement;
const props = { model: {} as ModelMeta, fields: [], row: job, busy: false };
const draw = () =>
  act(async () =>
    root.render(
      <>
        <SignOff {...props} />
        <JobReport {...props} />
      </>,
    ),
  );
/** Any write, or coming back to the window, makes the parts be read again. */
const readAgain = () => {
  data.mutations++;
  return draw();
};
const open = async () => {
  await draw();
  await click("Customer signs");
};

beforeEach(() => {
  answers.parts.mockReset();
  data.run.mockReset();
  data.notify.mockReset();
  data.mutations = 0;
  data.models = new Map<string, unknown>([
    ["field_service_job", { model: { fields: [], actions: [{ id: "field_service_job.sign" }] } }],
    ["field_service_part", part],
  ]);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("the parts in the sign-off dialog", () => {
  it("shows the parts and their total, and the customer can sign", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    data.run.mockResolvedValue({ kind: "ok", value: {} });
    await open();
    expect(dialog().textContent).toContain("Boiler pump");
    expect(dialog().textContent).toContain("900.00");
    await click("Sign");
    expect(data.run).toHaveBeenCalledWith("field_service_job.sign", {
      id: "j1",
      signed_by: "Ann Customer",
    });
    expect(dialog()).toBeNull();
  });

  it("says that they are loading, and neither Sign nor Enter signs until they are there", async () => {
    const answer = later();
    answers.parts.mockReturnValue(answer.answer);
    await open();
    expect(dialog().querySelector('[role="status"]')?.textContent).toBe("Loading…");
    expect(button("Sign")!.disabled).toBe(true);
    await enter();
    expect(data.run).not.toHaveBeenCalled();

    await answer.send(loaded(pump));
    expect(dialog().querySelector('[role="status"]')).toBeNull();
    expect(dialog().textContent).toContain("Boiler pump");
    expect(button("Sign")!.disabled).toBe(false);
  });

  it("says that they could not be loaded, and tries again with the typed name kept", async () => {
    answers.parts.mockResolvedValue(failed);
    await open();
    await type("Bo Customer");
    const alert = dialog().querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("Could not load records");
    expect(alert.textContent).toContain("Could not reach the server");
    expect(button("Sign")!.disabled).toBe(true);
    await enter();
    expect(data.run).not.toHaveBeenCalled();

    const answer = later();
    answers.parts.mockReturnValue(answer.answer);
    button("Try again")!.focus();
    await click("Try again");
    expect(dialog().querySelector('[role="alert"]')).toBeNull();
    expect(dialog().querySelector('[role="status"]')?.textContent).toBe("Loading…");
    // The button is gone: the focus is on the name, not lost outside the dialog.
    expect(document.activeElement).toBe(nameBox());

    await answer.send(loaded(pump));
    expect(dialog().textContent).toContain("900.00");
    expect(nameBox().value).toBe("Bo Customer");
    expect(button("Sign")!.disabled).toBe(false);
  });

  it("says it again when the second try fails too", async () => {
    answers.parts.mockResolvedValue(failed);
    await open();
    await click("Try again");
    expect(dialog().querySelector('[role="alert"]')).not.toBeNull();
    expect(button("Sign")!.disabled).toBe(true);
  });

  it("a job without parts can be signed", async () => {
    answers.parts.mockResolvedValue(loaded());
    await open();
    expect(dialog().querySelector('table, [role="status"], [role="alert"]')).toBeNull();
    expect(button("Sign")!.disabled).toBe(false);
  });

  it("without the parts model, or access to it, the job can be signed", async () => {
    data.models.delete("field_service_part");
    await open();
    expect(answers.parts).not.toHaveBeenCalled();
    expect(dialog().querySelector('table, [role="status"], [role="alert"]')).toBeNull();
    expect(button("Sign")!.disabled).toBe(false);
  });

  it("keeps the table and Sign while the parts are read again", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    await open();
    const answer = later();
    answers.parts.mockReturnValue(answer.answer);
    await readAgain();
    expect(dialog().textContent).toContain("Boiler pump");
    expect(dialog().querySelector('[role="status"]')).toBeNull();
    expect(button("Sign")!.disabled).toBe(false);

    await answer.send(loaded(pump, hose));
    expect(dialog().textContent).toContain("Hose");
    expect(dialog().textContent).toContain("910.00");
  });

  it("does not show the old parts when reading them again fails", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    await open();
    answers.parts.mockResolvedValue(failed);
    await readAgain();
    expect(dialog().textContent).not.toContain("Boiler pump");
    expect(dialog().querySelector('[role="alert"]')).not.toBeNull();
    expect(button("Sign")!.disabled).toBe(true);

    // The next read that works brings them back.
    answers.parts.mockResolvedValue(loaded(pump));
    await readAgain();
    expect(dialog().textContent).toContain("Boiler pump");
    expect(button("Sign")!.disabled).toBe(false);
  });

  it("starts afresh when it is opened again", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    await open();
    await click("Cancel");
    answers.parts.mockReturnValue(new Promise(() => {}));
    await click("Customer signs");
    expect(dialog().textContent).not.toContain("Boiler pump");
    expect(button("Sign")!.disabled).toBe(true);
  });

  it("marks the name as required, which is why Sign waits for it", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    await open();
    await type(" ");
    expect(button("Sign")!.disabled).toBe(true);
    expect(nameBox().required).toBe(true);
    expect(dialog().querySelector(".req")).not.toBeNull();
  });
});

describe("signing", () => {
  it("Enter twice sends one signature and shows one message", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    const first = later();
    data.run.mockReturnValueOnce(first.answer).mockResolvedValue(refused);
    await open();
    // Both presses in one go, before the page is drawn again.
    await act(async () => {
      const form = dialog().querySelector("form")!;
      form.requestSubmit();
      form.requestSubmit();
    });
    await enter();
    await first.send({ kind: "ok", value: {} });
    expect(data.run).toHaveBeenCalledTimes(1);
    expect(data.notify.mock.calls).toEqual([["Signed by Ann Customer", "ok"]]);
  });

  it("can be tried again after a refusal", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    data.run.mockResolvedValueOnce(refused).mockResolvedValue({ kind: "ok", value: {} });
    await open();
    await enter();
    expect(data.notify).toHaveBeenLastCalledWith("The job is locked", "error");
    expect(dialog()).not.toBeNull();
    await enter();
    expect(data.run).toHaveBeenCalledTimes(2);
    expect(data.notify).toHaveBeenLastCalledWith("Signed by Ann Customer", "ok");
    expect(dialog()).toBeNull();
  });
});

describe("the parts on the printed job report", () => {
  it("prints them with their total", async () => {
    answers.parts.mockResolvedValue(loaded(pump));
    await draw();
    expect(paper().textContent).toContain("Boiler pump");
    expect(paper().textContent).toContain("900.00");
  });

  it("says so under their name when they could not be loaded, also after they were", async () => {
    answers.parts.mockResolvedValue(failed);
    await draw();
    expect(paper().textContent).toContain("PartsCould not load records");

    answers.parts.mockResolvedValue(loaded(pump));
    await readAgain();
    expect(paper().textContent).toContain("Boiler pump");
    expect(paper().textContent).not.toContain("Could not load records");

    answers.parts.mockResolvedValue(failed);
    await readAgain();
    expect(paper().textContent).not.toContain("Boiler pump");
    expect(paper().textContent).toContain("PartsCould not load records");
  });

  it("says that they are still loading", async () => {
    answers.parts.mockReturnValue(new Promise(() => {}));
    await draw();
    expect(paper().textContent).toContain("PartsLoading…");
  });

  it("says nothing about parts when the job has none, or without the parts model", async () => {
    answers.parts.mockResolvedValue(loaded());
    await draw();
    expect(paper().textContent).not.toContain("Parts");
    data.models = new Map(data.models);
    data.models.delete("field_service_part");
    await readAgain();
    expect(paper().textContent).not.toContain("Parts");
  });
});
