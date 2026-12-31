// @vitest-environment jsdom
// The cell editor of the list (#87, #98): leaving the cell saves what was typed, Escape cancels,
// and an unset switch saved as No writes an explicit false. While it is saved, the control keeps the
// focus; a new value of the row keeps what was selected.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { InlineEdit } from "./InlineEdit.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});

let container: HTMLDivElement;
let root: Root;
let outside: HTMLButtonElement;

/** Draw the cell; drawn again with another row, the same cell goes on. */
async function mount(
  f: FieldMeta,
  row: Row,
  currency?: string,
  notify = vi.fn(),
  update = vi.fn(async () => null as (() => string) | null),
  optionState?: (option: string) => { disabled: boolean },
) {
  const done = vi.fn();
  const advance = vi.fn();
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[]}
        apps={[]}
        notify={notify}
        confirm={async () => true}
        linkFor={() => "#/"}
      >
        <InlineEdit
          field={f}
          row={row}
          currency={currency}
          update={update}
          done={done}
          advance={advance}
          optionState={optionState}
        />
      </DataProvider>,
    );
  });
  return { update, done, advance };
}

const input = () => container.querySelector<HTMLInputElement>("input")!;
const type = (v: string) =>
  act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(input(), v);
    input().dispatchEvent(new Event("input", { bubbles: true }));
  });
const key = (k: string) =>
  act(async () => {
    input().dispatchEvent(
      new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }),
    );
  });
const leave = () =>
  act(async () => {
    outside.focus();
  });

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  container = document.createElement("div");
  outside = document.createElement("button");
  document.body.append(container, outside);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  outside.remove();
});

describe("InlineEdit", () => {
  it("says a change was saved, and nothing when nothing changed (U112)", async () => {
    const notify = vi.fn();
    await mount(field("title"), { id: "r1", title: "Old" }, undefined, notify);
    await key("Enter");
    expect(notify).not.toHaveBeenCalled();
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount(field("title"), { id: "r1", title: "Old" }, undefined, notify);
    await type("New");
    await key("Enter");
    expect(notify).toHaveBeenCalledWith("Saved");
  });

  it("saves a changed value when the cell is left by a click elsewhere", async () => {
    const { update, done } = await mount(field("email"), { id: "r1", email: "old@x.test" });
    input().focus();
    await type("new@x.test");
    await leave();
    expect(update).toHaveBeenCalledWith("r1", { email: "new@x.test" });
    expect(done).toHaveBeenCalled();
  });

  it("Escape cancels: the blur that follows saves nothing", async () => {
    const { update, done } = await mount(field("email"), { id: "r1", email: "old@x.test" });
    input().focus();
    await type("never@x.test");
    await key("Escape");
    await leave();
    expect(update).not.toHaveBeenCalled();
    expect(done).toHaveBeenCalled();
  });

  it("leaving an unchanged cell writes nothing", async () => {
    const { update, done } = await mount(field("active", { kind: "bool" }), { id: "r1" });
    input().focus();
    await leave();
    expect(update).not.toHaveBeenCalled();
    expect(done).toHaveBeenCalled();
  });

  it("Enter on an unset switch shown as No writes an explicit false", async () => {
    const { update } = await mount(field("active", { kind: "bool" }), { id: "r1", active: null });
    input().focus();
    await key("Enter");
    expect(update).toHaveBeenCalledWith("r1", { active: false });
  });

  it("Enter on a switch already No writes nothing", async () => {
    const { update, done } = await mount(field("active", { kind: "bool" }), {
      id: "r1",
      active: false,
    });
    input().focus();
    await key("Enter");
    expect(update).not.toHaveBeenCalled();
    expect(done).toHaveBeenCalled();
  });

  it("reads an amount in the currency it was given, not the instance's (U099)", async () => {
    // A statement line of a yen journal: the row itself names no currency.
    const amount = field("amount", { kind: "money", ui: { currency_from: "journal_id.currency" } });
    const { update } = await mount(amount, { id: "r1", journal_id: "j1", amount: 13000 }, "JPY");
    expect(input().value).toBe("13000");
    await type("14000");
    await key("Enter");
    expect(update).toHaveBeenCalledWith("r1", { amount: 14000 });
  });
});

// Each kind of control: the stored value, what is chosen or typed, and a newer value of the row.
const kinds: [string, Partial<FieldMeta>, unknown, string, unknown, string][] = [
  ["title", {}, "one", "two", "three", "three"],
  ["currency", {}, "EUR", "SEK", "USD", "USD"],
  ["memo", { kind: "longtext" }, "one", "two", "three", "three"],
  ["page", { kind: "longtext", ui: { display: "markdown" } }, "one", "two", "three", "three"],
  ["count", { kind: "number" }, 100, "111", 222, "222"],
  ["size", { kind: "decimal", scale: 2, precision: 9 }, "1.50", "2.5", "3.25", "3.25"],
  ["amount", { kind: "money" }, 10000, "111", 22200, "222.00"],
  ["due", { kind: "date" }, "2026-03-10", "2026-04-05", "2026-05-06", "05/06/2026"],
  [
    "at",
    { kind: "datetime" },
    "2026-03-10T09:00:00Z",
    "2026-04-05 10:30",
    "2026-05-06T07:08:00Z",
    "05/06/2026 07:08",
  ],
  ["clock", { kind: "number", ui: { display: "time_of_day" } }, 540, "10:30", 675, "11:15"],
  ["span", { kind: "number", ui: { display: "duration_minutes" } }, 90, "2:30", 195, "3:15"],
  ["share", { kind: "number", ui: { display: "percent" } }, 10, "20", 30, "30"],
  ["rate", { kind: "number", ui: { display: "percent_bp" } }, 1900, "7", 2100, "21"],
  ["way", { kind: "number", ui: { display: "km_from_m" } }, 12000, "2", 3000, "3"],
  ["level", { kind: "select", options: ["low", "mid", "high"] }, "low", "mid", "high", "high"],
];
type Box = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;
const box = () => container.querySelector<Box>("input, textarea, select")!;
/** Type as a person does: in the place of what is selected, or at the caret. */
const put = (text: string) =>
  act(async () => {
    const el = document.activeElement as Box;
    if (el instanceof HTMLSelectElement) {
      el.value = text;
      el.dispatchEvent(new Event("change", { bubbles: true }));
      return;
    }
    // A number box does not tell its selection, so all of it is replaced.
    if (el.selectionStart === null)
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, text);
    else el.setRangeText(text, el.selectionStart, el.selectionEnd!, "end");
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
const press = (k: string, shiftKey = false) =>
  act(async () => {
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", { key: k, shiftKey, bubbles: true, cancelable: true }),
    );
  });

describe("a cell that is being saved", () => {
  it.each(kinds)(
    "keeps the focus in its control, so that Tab moves on: %s",
    async (n, extra, old, typed) => {
      for (const back of [false, true]) {
        let answer = () => {};
        const { update, advance, done } = await mount(
          field(n, extra),
          { id: "r1", [n]: old },
          undefined,
          undefined,
          vi.fn(() => new Promise<null>((ok) => (answer = () => ok(null)))),
        );
        const control = box();
        expect(document.activeElement).toBe(control);
        if (control instanceof HTMLInputElement) control.select();
        await put(typed);
        await press("Tab", back);
        expect(update).toHaveBeenCalledOnce();
        // A browser takes the focus from a control that is disabled or replaced; jsdom does not tell.
        expect(box()).toBe(control);
        expect(control.disabled).toBe(false);
        expect(document.activeElement).toBe(control);
        await act(async () => answer());
        expect(advance).toHaveBeenCalledExactlyOnceWith(back ? -1 : 1);
        expect(done).not.toHaveBeenCalled();
        await act(async () => root.unmount());
        root = createRoot(container);
      }
    },
  );
});

// A choice has no selection, and jsdom does not tell the one of a number box.
const texts = kinds.filter(([n]) => !["currency", "level", "share"].includes(n));
describe("a new value of the row under an open cell", () => {
  type Text = HTMLInputElement | HTMLTextAreaElement;
  const under = async (
    [n, extra, old, , newer]: (typeof kinds)[number],
    select: (el: Text) => void,
  ) => {
    await mount(field(n, extra), { id: "r1", [n]: old });
    const el = box() as Text;
    select(el);
    await mount(field(n, extra), { id: "r1", [n]: newer });
    expect(box()).toBe(el);
    expect(document.activeElement).toBe(el);
    return el;
  };

  it.each(texts)(
    "is all selected when the old one was, and typing replaces it: %s",
    async (...k) => {
      const el = await under(k, (x) => x.select());
      expect(el.value).toBe(k[5]);
      expect([el.selectionStart, el.selectionEnd]).toEqual([0, el.value.length]);
      await put("7");
      expect(el.value).toBe("7");
    },
  );

  it.each(texts)("has the caret at its end otherwise: %s", async (...k) => {
    for (const [from, to] of [
      [-1, -1],
      [1, 1],
      [0, 1],
    ] as const) {
      const at = (x: Text, i: number) => (i < 0 ? x.value.length : i);
      const el = await under(k, (x) => x.setSelectionRange(at(x, from), at(x, to)));
      expect(el.value).toBe(k[5]);
      expect([el.selectionStart, el.selectionEnd]).toEqual([el.value.length, el.value.length]);
      await act(async () => root.unmount());
      root = createRoot(container);
    }
  });

  it("does not take the place of what was typed, nor select it", async () => {
    const due = field("due", { kind: "date" });
    await mount(due, { id: "r1", due: "2026-03-10" });
    const el = box() as Text;
    el.select();
    await put("04/0");
    el.select();
    await mount(due, { id: "r1", due: "2026-05-06" });
    expect(el.value).toBe("04/0");
    await put("06/07/2026");
    const { update } = await mount(due, { id: "r1", due: "2026-05-07" });
    await press("Enter");
    expect(update).toHaveBeenCalledExactlyOnceWith("r1", { due: "2026-06-07" });
  });

  it("is written over by the first currency when that is chosen again: a choice is meant", async () => {
    const currency = field("currency");
    await mount(currency, { id: "r1", currency: "EUR" });
    await put("SEK");
    const { update } = await mount(currency, { id: "r1", currency: "GBP" });
    await put("EUR");
    expect(box().value).toBe("EUR");
    await press("Enter");
    expect(update).toHaveBeenCalledExactlyOnceWith("r1", { currency: "EUR" });
  });

  it.each([
    ["a number", field("count", { kind: "number" }), 10, 5, "100"],
    ["an amount", field("amount", { kind: "money" }), 1000, 500, "10.005"],
    ["a text", field("title"), "Call Anna", "Call Bob", "Call Anna today"],
  ])("does not come into %s that passes through the old one while it is typed", async (...k) => {
    const [, f, old, newer, text] = k;
    await mount(f, { id: "r1", [f.name]: old });
    (box() as Text).select();
    let update = vi.fn();
    for (const [i, letter] of [...text].entries()) {
      await put(letter);
      if (i === 0) ({ update } = (await mount(f, { id: "r1", [f.name]: newer })) as never);
    }
    expect(box().value).toBe(text);
    await press("Enter");
    const sent = f.name === "amount" ? 1000500 : f.name === "count" ? 100 : text;
    expect(update).toHaveBeenCalledExactlyOnceWith("r1", { [f.name]: sent });
  });

  describe("in an open calendar", () => {
    const due = field("due", { kind: "date" });
    const at = field("at", { kind: "datetime" });
    const day = () => (document.activeElement as HTMLElement).dataset.day;
    // jsdom has no popovers, and hides what is one: nothing in it could take the focus.
    beforeEach(() => {
      Object.assign(HTMLElement.prototype, {
        showPopover(this: HTMLElement) {
          this.removeAttribute("popover");
        },
        hidePopover() {},
      });
    });
    afterEach(() => {
      Reflect.deleteProperty(HTMLElement.prototype, "showPopover");
      Reflect.deleteProperty(HTMLElement.prototype, "hidePopover");
    });
    const calendar = async (f: FieldMeta, v: string) => {
      await mount(f, { id: "r1", [f.name]: v });
      await act(async () => container.querySelector<HTMLButtonElement>(".calbtn")!.click());
    };

    it("takes the focused day with it, so that Enter does not put the old one back", async () => {
      await calendar(due, "2026-03-10");
      expect(day()).toBe("2026-03-10");
      await mount(due, { id: "r1", due: "2026-05-06" });
      expect(day()).toBe("2026-05-06");
      await mount(due, { id: "r1", due: "2026-05-07" });
      expect(day()).toBe("2026-05-07");
      await press("ArrowRight");
      expect(day()).toBe("2026-05-08");
    });

    it("leaves the focus on the day the person moved to", async () => {
      await calendar(due, "2026-03-10");
      await press("ArrowRight");
      await mount(due, { id: "r1", due: "2026-05-06" });
      expect(day()).toBe("2026-03-11");
    });

    it("leaves the keyboard in the time box", async () => {
      await calendar(at, "2026-03-10T09:00:00Z");
      const time = container.querySelector<HTMLInputElement>(".caltime input")!;
      await act(async () => time.focus());
      await mount(at, { id: "r1", at: "2026-05-06T10:00:00Z" });
      expect(document.activeElement).toBe(time);
      expect(container.querySelector('[data-day="2026-05-06"]')!.getAttribute("tabindex")).toBe(
        "0",
      );
    });
  });

  it("leaves the calendar open, and a day is still picked in it", async () => {
    const due = field("due", { kind: "date" });
    await mount(due, { id: "r1", due: "2026-03-10" });
    await act(async () => container.querySelector<HTMLButtonElement>(".calbtn")!.click());
    const day = container.querySelector<HTMLButtonElement>('[data-day="2026-03-12"]')!;
    await mount(due, { id: "r1", due: "2026-03-11" });
    expect(day.isConnected).toBe(true);
    await act(async () => day.click());
    expect((box() as Text).value).toBe("03/12/2026");
  });
});

describe("a currency chosen while an earlier choice is saved", () => {
  const currency = field("currency");
  type Answer = (() => string) | null;
  /** The cell with a server that answers when it is told to, and keeps what it takes. */
  const start = async () => {
    const waiting: ((said: Answer) => void)[] = [];
    const update = vi.fn((_id: string, _patch: Record<string, unknown>) => {
      return new Promise<Answer>((ok) => waiting.push(ok));
    });
    const notify = vi.fn();
    const cell = await mount(
      currency,
      { id: "r1", currency: "EUR" },
      undefined,
      notify,
      update as never,
    );
    await put("SEK");
    await press("Enter");
    const answer = (said: Answer = null) => act(async () => waiting.shift()!(said));
    const sent = () => update.mock.calls.map(([, patch]) => patch.currency);
    return { ...cell, notify, answer, sent };
  };
  const refusal = () => "The period is closed";

  it("is saved after it, the last one only, and Tab then moves on", async () => {
    const { answer, sent, advance, done, notify } = await start();
    await put("USD");
    await put("NOK");
    expect(box().value).toBe("NOK");
    expect(document.activeElement).toBe(box());
    await press("Tab");
    expect(sent()).toEqual(["SEK"]);
    await answer();
    expect(sent()).toEqual(["SEK", "NOK"]);
    expect(advance).not.toHaveBeenCalled();
    expect(box()).toHaveProperty("disabled", false);
    await answer();
    expect(advance).toHaveBeenCalledExactlyOnceWith(1);
    expect(done).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledTimes(2);
  });

  it("is saved when it is the first one again, as the row holds the other by then", async () => {
    const { answer, sent, done } = await start();
    await put("EUR");
    await answer();
    expect(sent()).toEqual(["SEK", "EUR"]);
    await answer();
    expect(done).toHaveBeenCalledOnce();
  });

  it("is not sent again when it is the one that was just saved", async () => {
    const { answer, sent, done, notify } = await start();
    await put("USD");
    await put("SEK");
    await answer();
    expect(sent()).toEqual(["SEK"]);
    expect(notify).toHaveBeenCalledExactlyOnceWith("Saved");
    expect(done).toHaveBeenCalledOnce();
  });

  it("is saved when the earlier one was refused, and can be tried again when it is too", async () => {
    const { answer, sent, done } = await start();
    await put("NOK");
    await answer(refusal);
    expect(sent()).toEqual(["SEK", "NOK"]);
    await answer(refusal);
    expect(container.querySelector('[role="alert"]')!.textContent).toBe(refusal());
    expect(box().value).toBe("NOK");
    await press("Enter");
    expect(sent()).toEqual(["SEK", "NOK", "NOK"]);
    await answer();
    expect(done).toHaveBeenCalledOnce();
  });

  it("can be tried again when it is the first one, though the cell was opened with that", async () => {
    const { answer, sent, update, notify } = await start();
    await put("EUR");
    await answer();
    await mount(currency, { id: "r1", currency: "SEK" }, undefined, notify, update as never);
    await answer(refusal);
    await press("Enter");
    expect(sent()).toEqual(["SEK", "EUR", "EUR"]);
  });

  it("is dropped by Escape", async () => {
    const { answer, sent } = await start();
    await put("NOK");
    await press("Escape");
    await answer();
    expect(sent()).toEqual(["SEK"]);
  });
});

it("the next step of a workflow is not chosen while one is saved: which ones there are depends on it", async () => {
  let answer = () => {};
  const { update, done } = await mount(
    field("state", { kind: "select", options: ["draft", "open", "closed"] }),
    { id: "r1", state: "draft" },
    undefined,
    undefined,
    vi.fn(() => new Promise<null>((ok) => (answer = () => ok(null)))),
    () => ({ disabled: false }),
  );
  await put("open");
  await put("closed");
  expect(box().value).toBe("open");
  await act(async () => answer());
  expect(update).toHaveBeenCalledExactlyOnceWith("r1", { state: "open" });
  expect(done).toHaveBeenCalledOnce();
});
