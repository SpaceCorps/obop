// @vitest-environment jsdom
// The focus trap of a modal: Tab and Shift+Tab never leave the modal on top, wherever focus is.
// jsdom does not move focus on Tab, so `tab` does what a browser would do when the key is not
// stopped; `data-skip` marks in a case what a browser passes over.
import { act, useEffect, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { useFocusTrap } from "./hooks.ts";
import { Dialog, Menu, Tabs, ToastRegion } from "./index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

const render = (node: ReactNode) => act(async () => root.render(node));
const run = (change: () => void) => act(async () => change());
const noop = () => {};

const label = (e: Element | null) => e?.getAttribute("aria-label") ?? e?.textContent?.trim() ?? "";
const focused = () =>
  document.activeElement === document.body ? "(body)" : label(document.activeElement);
const el = (name: string) =>
  [...document.querySelectorAll<HTMLElement>("button, input, summary, h3, [contenteditable]")].find(
    (e) => label(e) === name,
  )!;
const dialog = (title: string) =>
  [...document.querySelectorAll<HTMLElement>(".dialog")].find(
    (d) => d.querySelector("h2")!.textContent === title,
  )!;
const sheet = () => document.querySelector<HTMLElement>("aside")!;
const focus = (e: HTMLElement) => run(() => e.focus());
const toBody = () => run(() => (document.activeElement as HTMLElement).blur());
/** Press the mouse on `target`, which takes no focus: it goes to `holder` round it. */
const pressOn = (target: Element, holder: HTMLElement) =>
  run(() => {
    target.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    holder.focus();
  });
const timers = () => act(() => new Promise((r) => setTimeout(r, 0)));

/** Press Tab (or Shift+Tab) as a browser does: where it is not stopped, focus moves on. */
async function tab(shift = false) {
  const at = document.activeElement ?? document.body;
  const stops = [
    ...document.querySelectorAll<HTMLElement>(
      "a[href], button, input, select, textarea, summary, [tabindex], [contenteditable]",
    ),
  ].filter(
    (e) =>
      e.getAttribute("tabindex") !== "-1" && !e.matches(":disabled, [data-skip] *, [data-skip]"),
  );
  if (shift) stops.reverse();
  // Read before the press: a menu takes itself away on Tab, and a browser goes on from its place.
  const side = shift ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING;
  const next = [...stops.filter((e) => at.compareDocumentPosition(e) & side), ...stops];
  const press = new KeyboardEvent("keydown", {
    key: "Tab",
    shiftKey: shift,
    bubbles: true,
    cancelable: true,
  });
  await act(async () => {
    // As in a browser: React draws what the press changed (a menu closes), then focus moves on, all
    // in one task, which no timer of the hook can come between.
    flushSync(() => void at.dispatchEvent(press));
    if (!press.defaultPrevented) next.find((e) => e.isConnected)?.focus();
  });
  return press;
}

/** Tab and Shift+Tab, several times each way, stay inside `modal`. */
async function stays(modal: HTMLElement) {
  for (const shift of [false, true])
    for (let i = 0; i < 8; i++) {
      await tab(shift);
      expect(
        modal.contains(document.activeElement),
        `${shift ? "Shift+" : ""}Tab ${i + 1} left for ${focused()}`,
      ).toBe(true);
    }
}

/** A page with something to reach on both sides of what it holds. */
const Page = ({ children }: { children: ReactNode }) => (
  <>
    <button>Behind</button>
    {children}
    <button>After</button>
  </>
);

/** A side sheet as the record panel is: modal only while `modal`, and focused itself on open. */
function Sheet({ modal = true, children }: { modal?: boolean; children?: ReactNode }) {
  const panel = useRef<HTMLElement>(null);
  useFocusTrap(panel, modal);
  useEffect(() => panel.current?.focus(), []);
  return (
    <aside ref={panel} tabIndex={-1} aria-label="Record" role={modal ? "dialog" : undefined}>
      {children}
    </aside>
  );
}

describe("Tab in a dialog", () => {
  it("goes to the other end from the dialog itself, as after a click on its text", async () => {
    await render(
      <Page>
        <Dialog title="Pay" onClose={noop} footer={<button>Charge</button>}>
          <p>To pay: 10</p>
        </Dialog>
      </Page>,
    );
    await focus(dialog("Pay"));
    await tab(true);
    expect(focused()).toBe("Charge");
    await focus(dialog("Pay"));
    await tab();
    expect(focused()).toBe("Close");
    await stays(dialog("Pay"));
  });

  it("moves focus itself on Tab from the dialog, not left to the browser", async () => {
    await render(
      <Dialog title="Pay" onClose={noop} footer={<button>Charge</button>}>
        <p>To pay: 10</p>
      </Dialog>,
    );
    await focus(dialog("Pay"));
    // Firefox and Safari go on from where the mouse was: from text below the footer, out of it.
    expect((await tab()).defaultPrevented).toBe(true);
    expect(focused()).toBe("Close");
  });

  it("is left to the browser while a control lies ahead", async () => {
    await render(<Dialog title="Pay" onClose={noop} footer={<button>Charge</button>} />);
    expect(focused()).toBe("Close");
    expect((await tab()).defaultPrevented).toBe(false);
    expect((await tab(true)).defaultPrevented).toBe(false);
  });

  it("brings focus back when the browser passes a link by and leaves, as Safari does", async () => {
    const focusing = vi.spyOn(HTMLElement.prototype, "focus");
    await render(
      <Page>
        <Dialog title="Apps" bare onClose={noop}>
          <a href="#crm" data-skip>
            CRM
          </a>
          <input aria-label="Filter" />
          <a href="#pos" data-skip>
            POS
          </a>
        </Dialog>
      </Page>,
    );
    for (const [shift, link] of [
      [false, "POS"],
      [true, "CRM"],
    ] as const) {
      await focus(el("Filter"));
      await tab(shift);
      await timers();
      expect(focused()).toBe(link);
      expect(focusing.mock.lastCall).toEqual([{ focusVisible: true }]);
    }
  });

  it("asks for the focus ring on what it moves focus to", async () => {
    // Safari draws none on focus a script moves after a click, and then Enter presses unseen.
    const focusing = vi.spyOn(HTMLElement.prototype, "focus");
    await render(<Dialog title="Pay" onClose={noop} footer={<button>Charge</button>} />);
    await focus(dialog("Pay"));
    await tab(true);
    expect(focused()).toBe("Charge");
    expect(focusing.mock.lastCall).toEqual([{ focusVisible: true }]);
  });

  it("goes on from where the mouse was pressed, when that takes no focus", async () => {
    await render(
      <Page>
        <Dialog title="Pay" onClose={noop} footer={<button>Charge</button>}>
          <button>Cash</button>
          <p>To pay: 10</p>
          <button>Card</button>
        </Dialog>
      </Page>,
    );
    const text = () => dialog("Pay").querySelector("p")!;
    await pressOn(text(), dialog("Pay"));
    await tab();
    expect(focused()).toBe("Card");
    await pressOn(text(), dialog("Pay"));
    await tab(true);
    expect(focused()).toBe("Cash");
    // Safari gives a pressed button no focus: Tab goes on from it all the same.
    await pressOn(el("Card"), dialog("Pay"));
    await tab();
    expect(focused()).toBe("Charge");
    // The Tab takes the spot: the dialog focused again, by a script, starts at its ends.
    await pressOn(text(), dialog("Pay"));
    await tab();
    await focus(dialog("Pay"));
    await tab();
    expect(focused()).toBe("Close");
  });

  it("goes on from what a script focused since the press, as a refusal is", async () => {
    await render(
      <Dialog title="Pay" onClose={noop}>
        <p>To pay: 10</p>
        <button>Cash</button>
        <h3 tabIndex={-1}>Refused</h3>
        <button>Card</button>
      </Dialog>,
    );
    await pressOn(dialog("Pay").querySelector("p")!, dialog("Pay"));
    await focus(el("Refused"));
    await tab();
    expect(focused()).toBe("Card");
  });

  it("goes on from a press in a form that lies in a dialog and takes focus itself", async () => {
    await render(
      <Dialog bare title="New customer" onClose={noop}>
        <Sheet modal={false}>
          <input aria-label="Name" />
          <p>Address</p>
          <input aria-label="City" />
        </Sheet>
      </Dialog>,
    );
    await pressOn(sheet().querySelector("p")!, sheet());
    await tab();
    expect(focused()).toBe("City");
  });

  it("goes on from a region that takes the focus of a press in it, not from the spot", async () => {
    await render(
      <Page>
        <Dialog bare title="Lines" onClose={noop}>
          <div tabIndex={0} aria-label="List">
            <p>First line</p>
          </div>
          <button>Ok</button>
        </Dialog>
      </Page>,
    );
    const list = dialog("Lines").querySelector<HTMLElement>('[aria-label="List"]')!;
    await pressOn(list.querySelector("p")!, list);
    await tab(true);
    expect(focused()).toBe("Ok");
  });

  it("comes back in from the body, where a button that turned disabled leaves focus", async () => {
    await render(
      <Page>
        <Dialog title="Pay" onClose={noop} footer={<button>Charge</button>} />
      </Page>,
    );
    for (const shift of [false, true]) {
      await toBody();
      await tab(shift);
      await timers();
      expect(dialog("Pay").contains(document.activeElement), focused()).toBe(true);
    }
  });

  /** A dialog whose `gone` part leaves when its button is used; Delete is its last button. */
  function Line({ whole = false }: { whole?: boolean }) {
    const [there, setThere] = useState(true);
    const remove = <button onClick={() => setThere(false)}>Remove</button>;
    return (
      <Page>
        <Dialog bare title="Line" onClose={noop}>
          <input aria-label="Product" />
          {whole && there && (
            <div>
              <input aria-label="Quantity" />
              <input aria-label="Price" />
              {remove}
            </div>
          )}
          {!whole && there && remove}
          <input aria-label="Note" />
          <button>Delete</button>
        </Dialog>
      </Page>
    );
  }
  const remove = () => run(() => el("Remove").click());

  it.each([
    ["the control", false],
    ["its whole row", true],
  ])("goes on from the place when %s has gone, without asking the browser", async (_, whole) => {
    for (const [shift, to] of [
      [true, "Product"],
      [false, "Note"],
    ] as const) {
      await render(<Line whole={whole} key={`${shift}`} />);
      await focus(el("Remove"));
      await remove();
      expect(focused()).toBe("(body)");
      // Not to an end of the dialog, where Delete is; Firefox would go there with Shift+Tab.
      expect((await tab(shift)).defaultPrevented).toBe(true);
      expect(focused()).toBe(to);
    }
  });

  it("goes on from a pressed button that has gone, where a press gives it no focus", async () => {
    // Safari: the focus of a click on a button goes to the dialog round it.
    for (const [shift, to] of [
      [true, "Product"],
      [false, "Note"],
    ] as const) {
      await render(<Line key={`${shift}`} />);
      await focus(el("Note"));
      await pressOn(el("Remove"), dialog("Line"));
      await remove();
      await tab(shift);
      expect(focused()).toBe(to);
    }
  });

  it.each<[string, string, string, (done: boolean, go: () => void) => ReactNode]>([
    [
      "a folder's files",
      "Contracts",
      "Add",
      (open, go) =>
        open ? (
          <button key="file">Add</button>
        ) : (
          <button key="folder" onClick={go}>
            Contracts
          </button>
        ),
    ],
    [
      "more rows",
      "Show more",
      "Add two",
      (more, go) => [
        <button key="one">Add one</button>,
        more ? (
          <button key="two">Add two</button>
        ) : (
          <button key="more" onClick={go}>
            Show more
          </button>
        ),
      ],
    ],
    [
      "the next line, drawn anew",
      "Remove A",
      "Remove B",
      (removed, go) =>
        removed ? (
          <button key="B-0">Remove B</button>
        ) : (
          [
            <button key="A-0" onClick={go}>
              Remove A
            </button>,
            <button key="B-1">Remove B</button>,
          ]
        ),
    ],
  ])("goes on to %s, drawn where the control was", async (_, press, to, part) => {
    function Part() {
      const [done, set] = useState(false);
      return (
        <Dialog bare title="Drive" onClose={noop}>
          <input aria-label="Search" />
          {part(done, () => set(true))}
          <button>Cancel</button>
        </Dialog>
      );
    }
    await render(<Part />);
    await focus(el(press));
    await run(() => el(press).click());
    await tab();
    expect(focused()).toBe(to);
  });

  it("does not go round to the last control from one that turned itself off", async () => {
    function Test() {
      const [sent, set] = useState(false);
      return (
        <Dialog bare title="Test" onClose={noop}>
          <button disabled={sent} onClick={() => set(true)}>
            Send test
          </button>
          <input aria-label="Name" />
          <button>Delete</button>
        </Dialog>
      );
    }
    await render(<Test />);
    await pressOn(el("Send test"), dialog("Test"));
    await run(() => el("Send test").click());
    await tab(true);
    expect(focused()).toBe("Name");
  });

  it("starts at the first control, not the last, when nothing is left that way", async () => {
    function First() {
      const [there, setThere] = useState(true);
      return (
        <Dialog bare title="Line" onClose={noop}>
          {there && <button onClick={() => setThere(false)}>Remove</button>}
          <input aria-label="Product" />
          <button>Delete</button>
        </Dialog>
      );
    }
    await render(<First />);
    await pressOn(el("Remove"), dialog("Line"));
    await remove();
    await tab(true);
    expect(focused()).toBe("Product");
  });

  it("goes back to what was drawn before a control that only lost the focus", async () => {
    function Rows() {
      const [more, set] = useState(false);
      return (
        <Dialog bare title="Rows" onClose={noop}>
          <button>Row one</button>
          {more && <button>Row two</button>}
          <button onClick={() => set(true)}>Show more</button>
          <button>Delete</button>
        </Dialog>
      );
    }
    await render(<Rows />);
    await focus(el("Show more"));
    await run(() => el("Show more").click());
    await toBody();
    await tab(true);
    expect(focused()).toBe("Row two");
  });

  it("forgets the spot pressed once the focus has gone elsewhere", async () => {
    function Value() {
      const [editing, set] = useState(false);
      return (
        <Dialog bare title="Field" onClose={noop}>
          <input aria-label="Name" />
          {editing && (
            <input
              aria-label="Value"
              autoFocus
              onKeyDown={(e) => e.key === "Enter" && set(false)}
            />
          )}
          <input aria-label="Note" />
          <button onClick={() => set(true)}>Set value</button>
          <button>Delete</button>
        </Dialog>
      );
    }
    await render(<Value />);
    await pressOn(el("Set value"), el("Set value"));
    await run(() => el("Set value").click());
    expect(focused()).toBe("Value");
    await run(() => {
      el("Value").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    // Enter closes the field: Tab goes on from its place, not from the button pressed to open it.
    await tab();
    expect(focused()).toBe("Note");
  });

  it.each([
    ["Shift+Tab", true, "Customer"],
    ["Tab", false, "Note"],
  ])("goes on with %s where it was after a second dialog closes", async (_, shift, want) => {
    // As in Safari, where a button takes no focus: the dialog under it keeps the focus, so that is
    // where it goes back to, and the button last pressed is one of the dialog that has gone.
    function Order() {
      const [asking, set] = useState(false);
      return (
        <>
          <Dialog bare title="Order" onClose={noop}>
            <input aria-label="Customer" />
            <button onClick={() => set(true)}>Remove line</button>
            <input aria-label="Note" />
            <button>Delete order</button>
          </Dialog>
          {asking && (
            <Dialog bare title="Sure" onClose={() => set(false)}>
              <button onClick={() => set(false)}>Keep</button>
            </Dialog>
          )}
        </>
      );
    }
    await render(<Order />);
    await pressOn(el("Remove line"), dialog("Order"));
    await run(() => el("Remove line").click());
    await pressOn(el("Keep"), dialog("Sure"));
    await run(() => el("Keep").click());
    expect(document.activeElement).toBe(dialog("Order"));
    await tab(shift);
    expect(focused()).toBe(want);
  });

  it("wraps as usual from a control a script focused under another dialog", async () => {
    let set: (s: { row: boolean; upper: boolean }) => void = noop;
    function Lines() {
      const [s, setState] = useState({ row: true, upper: false });
      set = setState;
      return (
        <>
          <Dialog bare title="Lines" onClose={noop}>
            <input aria-label="Product" />
            {s.row && <button>Row</button>}
            <button>Save</button>
          </Dialog>
          {s.upper && <Dialog title="Line" onClose={noop} />}
        </>
      );
    }
    await render(<Lines />);
    await focus(el("Row"));
    await run(() => set({ row: true, upper: true }));
    await focus(el("Product")); // while the other dialog is open, so it is not seen below
    await run(() => set({ row: false, upper: true }));
    await run(() => set({ row: false, upper: false }));
    await tab(true);
    expect(focused()).toBe("Save");
  });

  it("goes on from where the person was after a press outside, as on a toast", async () => {
    await render(
      <Page>
        <Dialog title="Pay" onClose={noop} footer={<button>Delete</button>}>
          <input aria-label="Product" />
        </Dialog>
        <ToastRegion items={[{ id: 1, text: "Saved", tone: "ok" }]} onDismiss={noop} />
      </Page>,
    );
    await focus(el("Product"));
    await pressOn(el("Dismiss"), el("Dismiss"));
    await tab(true);
    expect(focused()).toBe("Close");
    await focus(el("Product"));
    // The toast is gone with its button.
    await pressOn(el("Dismiss"), el("Dismiss"));
    await toBody();
    await tab(true);
    expect(focused()).toBe("Close");
  });

  it("comes back in from a toast that lies over it", async () => {
    await render(
      <Page>
        <Dialog title="Close register" onClose={noop} />
        <ToastRegion items={[{ id: 1, text: "Saved", tone: "ok" }]} onDismiss={noop} />
      </Page>,
    );
    for (const shift of [false, true]) {
      await focus(el("Dismiss"));
      await tab(shift);
      expect(dialog("Close register").contains(document.activeElement), focused()).toBe(true);
    }
  });

  it.each<[string, ReactNode, string?]>([
    [
      "taken out of the order",
      <button tabIndex={-1} key="x">
        x
      </button>,
    ],
    [
      "hidden",
      <button hidden data-skip key="x">
        x
      </button>,
    ],
    [
      "not displayed",
      <div style={{ display: "none" }} data-skip key="x">
        <button>x</button>
      </div>,
    ],
    [
      "invisible",
      <button style={{ visibility: "hidden" }} data-skip key="x">
        x
      </button>,
    ],
    [
      "inert",
      <div inert data-skip key="x">
        <button>x</button>
      </div>,
    ],
    [
      "in a disabled fieldset",
      <fieldset disabled key="x">
        <button>x</button>
      </fieldset>,
    ],
    [
      "in a closed fold",
      <details key="x">
        <summary>Fold</summary>
        <button data-skip>x</button>
      </details>,
      "Fold",
    ],
  ])("wraps from the last stop when what follows it is %s", async (_, after, last = "Done") => {
    await render(
      <Page>
        <Dialog title="Pay" onClose={noop}>
          <button>Done</button>
          {after}
        </Dialog>
      </Page>,
    );
    await focus(el(last));
    await tab();
    expect(focused()).toBe("Close");
    await tab(true);
    expect(focused()).toBe(last);
    await stays(dialog("Pay"));
  });

  it("starts at the first control Tab stops on, and wraps from it", async () => {
    await render(
      <Page>
        <Dialog bare title="Pick" onClose={noop}>
          <Tabs
            label="Kind"
            idPrefix="k"
            value="b"
            onChange={noop}
            tabs={[
              { id: "a", label: "A" },
              { id: "b", label: "B" },
            ]}
          />
          <button>Ok</button>
        </Dialog>
      </Page>,
    );
    expect(focused()).toBe("B");
    await tab(true);
    expect(focused()).toBe("Ok");
    await stays(dialog("Pick"));
  });

  it("stops on a fold's heading and on an editable text", async () => {
    await render(
      <Page>
        <Dialog title="Note" onClose={noop}>
          <button>Done</button>
          <details>
            <summary>Fold</summary>
          </details>
          <div contentEditable suppressContentEditableWarning aria-label="Text">
            words
          </div>
        </Dialog>
      </Page>,
    );
    await focus(el("Close"));
    await tab(true);
    expect(focused()).toBe("Text");
    await tab(true);
    expect(focused()).toBe("Fold");
    await stays(dialog("Note"));
  });

  it("takes a group of radios as the one stop on its chosen one", async () => {
    const radios = (name: string, chosen: string) =>
      ["x", "y", "z"].map((v) => (
        <input
          key={v}
          type="radio"
          name={name}
          aria-label={`${name} ${v}`}
          defaultChecked={v === chosen}
          data-skip={v === chosen ? undefined : true}
        />
      ));
    await render(
      <Page>
        <Dialog bare title="Plan" onClose={noop}>
          {radios("first", "z")}
          <button>Ok</button>
          {radios("last", "x")}
        </Dialog>
      </Page>,
    );
    expect(focused()).toBe("first z");
    await tab(true);
    expect(focused()).toBe("last x");
    await tab();
    expect(focused()).toBe("first z");
    await stays(dialog("Plan"));
  });

  it("goes round from a heading given focus before the first control", async () => {
    await render(
      <Page>
        <Dialog bare title="Import" onClose={noop}>
          <h3 tabIndex={-1}>Result</h3>
          <button>Ok</button>
        </Dialog>
      </Page>,
    );
    await focus(el("Result"));
    await tab(true);
    expect(focused()).toBe("Ok");
  });

  it("goes past a menu from one of its entries, to the first control when it ends the dialog", async () => {
    const menu = (
      <Menu
        ariaLabel="More"
        trigger="More"
        items={[
          { label: "Copy", onSelect: noop },
          { label: "Delete", onSelect: noop },
        ]}
      />
    );
    for (const [after, to] of [
      [null, "Close"],
      [<button key="ok">Ok</button>, "Ok"],
    ] as const) {
      await render(
        <Page>
          <Dialog title="Row" onClose={noop}>
            {menu}
            {after}
          </Dialog>
        </Page>,
      );
      await run(() => el("More").click());
      expect(focused()).toBe("Copy");
      await tab();
      expect(focused()).toBe(to);
      expect(document.querySelector('[role="menu"]')).toBeNull();
    }
  });

  it("starts on the marked control, also when it is not the first", async () => {
    await render(
      <Dialog
        title="Delete?"
        onClose={noop}
        footer={
          <>
            <button data-autofocus>Cancel</button>
            <button>Delete</button>
          </>
        }
      />,
    );
    expect(focused()).toBe("Cancel");
  });

  it("leaves alone a Tab that a control took for itself", async () => {
    await render(
      <Page>
        <Dialog title="Pick" onClose={noop}>
          <button
            onKeyDown={(e) => {
              if (e.key !== "Tab") return;
              e.preventDefault();
              el("After").focus(); // as into a list of its own, drawn outside the dialog
            }}
          >
            Field
          </button>
          <button>Ok</button>
        </Dialog>
      </Page>,
    );
    await focus(el("Field"));
    await tab();
    await timers();
    expect(focused()).toBe("After");
  });

  it("does not take focus back from a dialog that opened as Tab moved on", async () => {
    function Lines() {
      const [asking, ask] = useState(false);
      return (
        <>
          <Dialog title="Lines" onClose={noop}>
            <button>Row</button>
            <button onFocus={() => ask(true)}>Next</button>
          </Dialog>
          {asking && <Dialog title="Sure?" onClose={noop} />}
        </>
      );
    }
    await render(<Lines />);
    await focus(el("Row"));
    await tab();
    await timers();
    expect(dialog("Sure?").contains(document.activeElement), focused()).toBe(true);
  });

  it("starts on the first control when the marked one is disabled", async () => {
    function Assistant() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button onClick={() => setOpen(true)}>Ask</button>
          {open && (
            <Dialog bare title="Assistant" onClose={noop}>
              <button>Chats</button>
              <textarea data-autofocus disabled />
            </Dialog>
          )}
        </>
      );
    }
    await render(<Assistant />);
    await focus(el("Ask"));
    await run(() => el("Ask").click());
    expect(focused()).toBe("Chats");
  });
});

describe("Tab with a side sheet, and with dialogs on top of each other", () => {
  it("stays in a sheet that focuses itself", async () => {
    await render(
      <Page>
        <Sheet>
          <button>Edit</button>
          <button>Save</button>
        </Sheet>
      </Page>,
    );
    expect(document.activeElement).toBe(sheet());
    await tab(true);
    expect(focused()).toBe("Save");
    await stays(sheet());
  });

  it("stays in a dialog over a sheet", async () => {
    await render(
      <Page>
        <Sheet>
          <button>Save</button>
        </Sheet>
        <Dialog title="Discard?" onClose={noop} footer={<button>Keep editing</button>}>
          <p>You have changes.</p>
        </Dialog>
      </Page>,
    );
    await focus(dialog("Discard?"));
    await tab(true);
    expect(focused()).toBe("Keep editing");
    await stays(dialog("Discard?"));
  });

  it.each([true, false])(
    "stays in the form a picker opens in a dialog (that form modal itself: %s)",
    async (modal) => {
      await render(
        <Page>
          <Dialog bare title="New customer" onClose={noop}>
            <Sheet modal={modal}>
              <input aria-label="Name" />
              <button>Create</button>
            </Sheet>
          </Dialog>
        </Page>,
      );
      await focus(sheet());
      await tab(true);
      expect(focused()).toBe("Create");
      await stays(sheet());
    },
  );

  it("stays in the upper of two dialogs, also from a control of the lower one", async () => {
    await render(
      <Page>
        <Dialog title="Lower" onClose={noop} footer={<button>Run</button>} />
        <Dialog title="Upper" onClose={noop} footer={<button>Ok</button>}>
          <p>Sure?</p>
        </Dialog>
      </Page>,
    );
    await focus(dialog("Upper"));
    await tab(true);
    expect(focused()).toBe("Ok");
    await focus(el("Run"));
    await tab();
    expect(dialog("Upper").contains(document.activeElement), focused()).toBe(true);
    await stays(dialog("Upper"));
  });

  it("stays in the outer of two dialogs opened together, which lies over the one inside it", async () => {
    await render(
      <Page>
        <Dialog bare title="outer" onClose={noop}>
          <button>Outer ok</button>
          <Dialog bare title="inner" onClose={noop}>
            <button>Inner ok</button>
          </Dialog>
        </Dialog>
      </Page>,
    );
    await focus(dialog("outer"));
    await tab(true);
    expect(focused()).toBe("Outer ok");
    await stays(dialog("outer"));
  });

  it("leaves focus in a dialog when the sheet under it switches on or off", async () => {
    let setModal: (modal: boolean) => void = noop;
    let setAsking: (asking: boolean) => void = noop;
    function Record() {
      const [modal, set] = useState(false);
      const [asking, ask] = useState(false);
      [setModal, setAsking] = [set, ask];
      return (
        <Page>
          <Sheet modal={modal}>
            <button>More</button>
          </Sheet>
          {asking && <Dialog title="Delete?" onClose={noop} footer={<button>Delete</button>} />}
        </Page>
      );
    }
    await render(<Record />);
    await run(() => setAsking(true));
    await focus(el("Delete"));
    // The window is made narrow: the record becomes a modal sheet under the question.
    await run(() => setModal(true));
    expect(focused()).toBe("Delete");
    await stays(dialog("Delete?"));
    await focus(el("Delete"));
    // And wide again.
    await run(() => setModal(false));
    expect(focused()).toBe("Delete");
    // Opened as a sheet from the page, then made wide under a question of its own.
    await run(() => setAsking(false));
    await focus(el("Behind"));
    await run(() => setModal(true));
    await run(() => setAsking(true));
    await focus(el("Delete"));
    await run(() => setModal(false));
    expect(focused()).toBe("Delete");
  });

  it("goes into the sheet again after a dialog closed with nowhere to return to", async () => {
    let setAsking: (asking: boolean) => void = noop;
    function Record() {
      const [asking, ask] = useState(false);
      setAsking = ask;
      return (
        <Page>
          <Sheet>
            <button>Store record</button>
          </Sheet>
          {asking && <Dialog title="Discard?" onClose={noop} />}
        </Page>
      );
    }
    await render(<Record />);
    await toBody(); // a press on the scrim leaves nothing focused
    await run(() => setAsking(true));
    await run(() => setAsking(false));
    await tab();
    await timers();
    expect(focused()).toBe("Store record");
  });

  it("returns focus to a redrawn opener in the dialog below, not to its twin on the page", async () => {
    let setState: (s: { drawn: number; upper: boolean }) => void = noop;
    function Lines() {
      const [s, set] = useState({ drawn: 1, upper: false });
      setState = set;
      return (
        <>
          <button>Add</button>
          <Dialog title="Lines" onClose={noop}>
            <button key={s.drawn}>Add</button>
          </Dialog>
          {s.upper && <Dialog title="Line" onClose={noop} />}
        </>
      );
    }
    await render(<Lines />);
    const inLines = () => dialog("Lines").querySelector<HTMLElement>(".dialog-body button")!;
    await focus(inLines());
    await run(() => setState({ drawn: 1, upper: true }));
    await run(() => setState({ drawn: 2, upper: true }));
    await run(() => setState({ drawn: 2, upper: false }));
    expect(document.activeElement).toBe(inLines());
  });

  it("does not bring focus back behind a dialog that opened since", async () => {
    let setState: (s: { dialog: string; busy: boolean }) => void = noop;
    const later = () => act(async () => new Promise((done) => setTimeout(done, 350)));
    function Work() {
      const [s, set] = useState({ dialog: "", busy: false });
      setState = set;
      return (
        <>
          <button disabled={s.busy}>Run</button>
          {s.dialog && <Dialog key={s.dialog} title={s.dialog} onClose={noop} />}
        </>
      );
    }
    await later(); // the delayed returns of the cases before are over
    await render(<Work />);
    await focus(el("Run"));
    await run(() => setState({ dialog: "Ask", busy: false }));
    // It closes while its work holds the button: the return of focus is tried again later.
    await run(() => setState({ dialog: "Ask", busy: true }));
    await run(() => setState({ dialog: "", busy: true }));
    await run(() => setState({ dialog: "Next", busy: true }));
    await toBody();
    await run(() => setState({ dialog: "Next", busy: false }));
    await later();
    expect(focused()).not.toBe("Run");
  });
});
