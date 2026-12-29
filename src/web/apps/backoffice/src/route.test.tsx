// @vitest-environment jsdom
// What the route asks before it lets go of the page (route.ts, leaveGuard.ts): unsaved changes in
// the form (`nav.dirty`, set by the record panel), something that is lost for good (a hold,
// `useLeaveHold`: the signing link that is shown once), both, or neither. Tested through the two ways
// out the app uses: `go()` (the palette, the panel's close button) and the browser's own address
// change (Back, a swipe, a typed address). The question is `nav.ask`, which App.tsx wires to its
// confirm dialog; here it is a spy. While a save is on its way (`nav.saving`) both ways out wait
// for it and ask nothing about the changes that are being saved.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { useLeaveHold, type LeaveQuestion } from "./leaveGuard.ts";
import { nav, useRoute, type Go } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let go: Go;
let setHold: (q: LeaveQuestion | null) => void;
let setHold2: (q: LeaveQuestion | null) => void;

function Held() {
  const [q, set] = useState<LeaveQuestion | null>(null);
  setHold = set;
  useLeaveHold(q);
  return null;
}
/** A second thing that can be lost, held at the same time. */
function HeldToo() {
  const [q, set] = useState<LeaveQuestion | null>(null);
  setHold2 = set;
  useLeaveHold(q);
  return null;
}
function Page() {
  const [route, g] = useRoute();
  go = g;
  return (
    <>
      <Held />
      <HeldToo />
      <p>{route.model === "lead" ? "elsewhere" : "here"}</p>
    </>
  );
}

const UNSAVED = "You have unsaved changes. Leave and discard them?";
const hold: LeaveQuestion = {
  message: "The thing is lost if you leave. Leave anyway?",
  leave: "Leave without it",
  stay: "Stay with it",
};
const both = "You have unsaved changes, and the thing is lost. Leave anyway?";
const second: LeaveQuestion = {
  message: "The other thing is lost as well. Leave anyway?",
  leave: "Leave without the other",
  stay: "Stay with the other",
};

const settle = () =>
  act(async () => {
    await new Promise((done) => setTimeout(done, 0));
  });
const text = () => container.textContent ?? "";
const answerWith = (leave: boolean) => {
  const ask = vi.fn(async (_message: string, _leave: string, _stay: string) => leave);
  nav.ask = ask;
  return ask;
};
/** Answer the questions one after the other: the first call gets the first answer, and so on. */
const answerInTurn = (...leave: boolean[]) => {
  let n = 0;
  const ask = vi.fn(async (_message: string, _leave: string, _stay: string) => leave[n++] ?? false);
  nav.ask = ask;
  return ask;
};

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  history.replaceState(null, "", "/");
  nav.ask = null;
  nav.dirty = null;
  nav.saving = null;
  nav.save = null;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root.render(<Page />);
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  nav.ask = null;
  nav.dirty = null;
  nav.saving = null;
  nav.save = null;
});

describe("go(): the palette, the panel's close button", () => {
  const leaveTo = async () => {
    await act(async () => go({ app: "crm", model: "lead" }));
    await settle();
  };

  it("asks nothing when nothing is unsaved and nothing is held", async () => {
    const ask = answerWith(false);
    await leaveTo();
    expect(ask).not.toHaveBeenCalled();
    expect(text()).toBe("elsewhere");
  });

  it("asks the unsaved-changes question, with its two buttons, when the form is dirty", async () => {
    const ask = answerWith(false);
    nav.dirty = () => true;
    await leaveTo();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenCalledWith(UNSAVED, "Leave and discard", "Keep editing");
    expect(text(), "went although they chose to keep editing").toBe("here");
  });

  it("goes when the person answers that they leave and discard", async () => {
    answerWith(true);
    nav.dirty = () => true;
    await leaveTo();
    expect(text()).toBe("elsewhere");
  });

  it("asks the held question, with its buttons, when something is lost for good", async () => {
    const ask = answerWith(false);
    await act(async () => setHold(hold));
    await leaveTo();
    expect(ask).toHaveBeenCalledWith(hold.message, hold.leave, hold.stay);
    expect(text()).toBe("here");
  });

  it("asks one question that names both when the form is dirty and something is held", async () => {
    const ask = answerWith(false);
    nav.dirty = () => true;
    await act(async () => setHold({ ...hold, whenUnsaved: both }));
    await leaveTo();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenCalledWith(both, "Leave anyway", "Stay");
    expect(text()).toBe("here");
  });

  it("asks the held question after the unsaved-changes question when the hold has no wording for both", async () => {
    const ask = answerInTurn(true, false);
    nav.dirty = () => true;
    await act(async () => setHold(hold));
    await leaveTo();
    expect(ask.mock.calls).toEqual([
      [UNSAVED, "Leave and discard", "Keep editing"],
      [hold.message, hold.leave, hold.stay],
    ]);
    expect(text(), "went although the second question was answered with stay").toBe("here");
  });

  it("goes only when every question is answered with leave", async () => {
    const ask = answerInTurn(true, true);
    nav.dirty = () => true;
    await act(async () => setHold(hold));
    await leaveTo();
    expect(ask).toHaveBeenCalledTimes(2);
    expect(text()).toBe("elsewhere");
  });

  it("asks no further question once one is answered with stay", async () => {
    const ask = answerInTurn(false, true);
    nav.dirty = () => true;
    await act(async () => setHold(hold));
    await leaveTo();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask.mock.calls[0]![0]).toBe(UNSAVED);
    expect(text()).toBe("here");
  });

  it("asks about every thing that is held, in the order they were taken", async () => {
    const ask = answerInTurn(true, true);
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    await leaveTo();
    expect(ask.mock.calls).toEqual([
      [hold.message, hold.leave, hold.stay],
      [second.message, second.leave, second.stay],
    ]);
    expect(text()).toBe("elsewhere");
  });

  it("stays when the second of two held things is answered with stay", async () => {
    const ask = answerInTurn(true, false);
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    await leaveTo();
    expect(ask).toHaveBeenCalledTimes(2);
    expect(text()).toBe("here");
  });

  it("joins the unsaved changes to the first hold and asks the other hold on its own", async () => {
    const ask = answerInTurn(true, true);
    nav.dirty = () => true;
    await act(async () => setHold({ ...hold, whenUnsaved: both }));
    await act(async () => setHold2(second));
    await leaveTo();
    expect(ask.mock.calls).toEqual([
      [both, "Leave anyway", "Stay"],
      [second.message, second.leave, second.stay],
    ]);
  });

  it("asks about a hold that has no wording for the unsaved changes even when it is the second", async () => {
    const ask = answerInTurn(true, true, true);
    nav.dirty = () => true;
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    await leaveTo();
    expect(ask.mock.calls.map((c) => c[0])).toEqual([UNSAVED, hold.message, second.message]);
  });

  it("asks no more about a hold that was given up", async () => {
    const ask = answerInTurn(true, true);
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    await act(async () => setHold(null));
    await leaveTo();
    expect(ask.mock.calls.map((c) => c[0])).toEqual([second.message]);
  });

  it("stops asking about the held thing once it is given up, and still asks about the form", async () => {
    const ask = answerWith(false);
    nav.dirty = () => true;
    await act(async () => setHold({ ...hold, whenUnsaved: both }));
    await act(async () => setHold(null));
    await leaveTo();
    expect(ask).toHaveBeenCalledWith(UNSAVED, "Leave and discard", "Keep editing");
  });

  it("goes without asking when nothing can ask", async () => {
    nav.dirty = () => true;
    await act(async () => setHold(hold));
    await leaveTo();
    expect(text()).toBe("elsewhere");
  });
});

describe("go() to the address that is already shown (Save, Ctrl+S under the open dialog)", () => {
  // Saving a record goes to the record's own address, which is the one on screen. Nothing is left, so
  // nothing is asked, whatever is unsaved or held: a question about a link that is not going
  // anywhere teaches the person to click "Leave anyway" on the one prompt that matters.
  const lead = async () => {
    await act(async () => go({ app: "crm", model: "lead" }));
    await settle();
  };

  it("asks nothing when the address does not change, although the form is dirty and a hold exists", async () => {
    await lead();
    const ask = answerWith(false);
    nav.dirty = () => true;
    await act(async () => setHold({ ...hold, whenUnsaved: both }));
    await lead();
    expect(ask).not.toHaveBeenCalled();
    expect(text()).toBe("elsewhere");
  });

  it("counts the home address as unchanged when the page opened with no address at all", async () => {
    const ask = answerWith(false);
    await act(async () => setHold(hold));
    await act(async () => go({}));
    await settle();
    expect(ask).not.toHaveBeenCalled();
  });

  it("counts an empty view as no view", async () => {
    await lead();
    const ask = answerWith(false);
    await act(async () => setHold(hold));
    await act(async () => go({ app: "crm", model: "lead", view: "" }));
    await settle();
    expect(ask).not.toHaveBeenCalled();
  });

  it("still asks when the record or the view in the address changes", async () => {
    await lead();
    const ask = answerWith(false);
    await act(async () => setHold(hold));
    await act(async () => go({ app: "crm", model: "lead", id: "other" }));
    await settle();
    expect(ask).toHaveBeenCalledTimes(1);
    await act(async () => go({ app: "crm", model: "lead", view: "kanban" }));
    await settle();
    expect(ask).toHaveBeenCalledTimes(2);
    await act(async () => go({ app: "sales", model: "lead" }));
    await settle();
    expect(ask).toHaveBeenCalledTimes(3);
  });
});

describe("the browser's own address change: Back, a swipe", () => {
  const change = async () => {
    await act(async () => {
      location.hash = "#/crm/lead";
    });
    await settle();
  };

  it("asks the unsaved-changes question and puts the address back", async () => {
    const ask = answerWith(false);
    nav.dirty = () => true;
    const here = location.hash;
    await change();
    expect(ask).toHaveBeenCalledWith(UNSAVED, "Leave and discard", "Keep editing");
    expect(location.hash).toBe(here || "#/");
    expect(text()).toBe("here");
  });

  it("goes to the new address when the person leaves and discards", async () => {
    answerWith(true);
    nav.dirty = () => true;
    await change();
    await settle();
    expect(location.hash).toBe("#/crm/lead");
    expect(text()).toBe("elsewhere");
  });

  it("shows the page when the address is that one already, and asks at the next change", async () => {
    let leave!: (answer: boolean) => void;
    const ask = vi.fn(() => new Promise<boolean>((resolve) => (leave = resolve)));
    nav.ask = ask;
    nav.dirty = () => true;
    await change();
    // Made up: the address changes under the open question, and no `hashchange` tells.
    history.replaceState(null, "", "#/crm/lead");
    await act(async () => leave(true));
    await settle();
    expect.soft(text()).toBe("elsewhere");
    await act(async () => {
      location.hash = "#/crm/party";
    });
    await settle();
    expect(ask).toHaveBeenCalledTimes(2);
    expect(location.hash).toBe("#/crm/lead");
  });

  it("asks the one question that names both", async () => {
    const ask = answerWith(false);
    nav.dirty = () => true;
    await act(async () => setHold({ ...hold, whenUnsaved: both }));
    await change();
    expect(ask).toHaveBeenCalledWith(both, "Leave anyway", "Stay");
  });

  it("asks about every thing that is held, and goes only when each is answered with leave", async () => {
    const ask = answerInTurn(true, true);
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    await change();
    await settle();
    expect(ask.mock.calls.map((c) => c[0])).toEqual([hold.message, second.message]);
    expect(location.hash).toBe("#/crm/lead");
    expect(text()).toBe("elsewhere");
  });

  it("puts the address back and stays when the second question is answered with stay", async () => {
    const ask = answerInTurn(true, false);
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    const here = location.hash;
    await change();
    await settle();
    expect(ask).toHaveBeenCalledTimes(2);
    expect(location.hash).toBe(here || "#/");
    expect(text()).toBe("here");
  });

  it("asks nothing when nothing is unsaved and nothing is held", async () => {
    const ask = answerWith(false);
    await change();
    expect(ask).not.toHaveBeenCalled();
    expect(text()).toBe("elsewhere");
  });
});

describe("a save that is on its way: Create, then Escape before the server has answered", () => {
  // The record panel's state while it saves: the form is still dirty and `nav.saving` is a promise
  // that settles when the save is over. `finish` is the end of the save.
  let dirty: boolean;
  let saving: Promise<void> | null;
  let over: () => void;
  const finish = async (saved: boolean, then?: () => void) => {
    await act(async () => {
      if (saved) dirty = false;
      saving = null;
      then?.();
      over();
    });
    await settle();
  };

  beforeEach(() => {
    dirty = true;
    saving = new Promise<void>((done) => (over = done));
    nav.dirty = () => dirty;
    nav.saving = () => saving;
  });

  it("go() asks nothing while the save is on its way, and goes when it has worked", async () => {
    const ask = answerWith(false);
    await act(async () => go({ app: "crm", model: "lead" }));
    await settle();
    expect(ask, "asked to discard what is being saved").not.toHaveBeenCalled();
    expect(text(), "left before the save was over").toBe("here");
    await finish(true);
    expect(ask).not.toHaveBeenCalled();
    expect(text()).toBe("elsewhere");
  });

  it("go() asks the unsaved-changes question once the save was refused", async () => {
    const ask = answerWith(false);
    await act(async () => go({ app: "crm", model: "lead" }));
    await settle();
    expect(ask).not.toHaveBeenCalled();
    await finish(false);
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenCalledWith(UNSAVED, "Leave and discard", "Keep editing");
    expect(text()).toBe("here");
  });

  it("the way out follows the address the save itself goes to (a new record gets its id)", async () => {
    const ask = answerWith(false);
    await act(async () => go({ app: "crm", model: "lead" }));
    await settle();
    // The save is over and puts the saved record in the address, as `onSaved` does.
    await finish(true, () => go({ app: "crm", model: "party", id: "saved" }));
    expect(ask).not.toHaveBeenCalled();
    expect(location.hash).toBe("#/crm/lead");
    expect(text()).toBe("elsewhere");
  });

  it("go() to the address that is already shown does not wait (the save goes to its own record)", async () => {
    expect(location.hash).toBe("");
    await act(async () => go({}));
    expect(location.hash, "held back although nothing is left behind").toBe("#/");
  });

  it("the browser's own address change waits too: the address is put back, then taken again", async () => {
    const ask = answerWith(false);
    const here = location.hash;
    await act(async () => {
      location.hash = "#/crm/lead";
    });
    await settle();
    expect(ask).not.toHaveBeenCalled();
    expect(location.hash).toBe(here || "#/");
    expect(text()).toBe("here");
    await finish(true);
    await settle();
    expect(ask).not.toHaveBeenCalled();
    expect(location.hash).toBe("#/crm/lead");
    expect(text()).toBe("elsewhere");
  });

  it("the browser's own address change asks once the save was refused", async () => {
    const ask = answerWith(false);
    const here = location.hash;
    await act(async () => {
      location.hash = "#/crm/lead";
    });
    await settle();
    await finish(false);
    await settle();
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenCalledWith(UNSAVED, "Leave and discard", "Keep editing");
    expect(location.hash).toBe(here || "#/");
    expect(text()).toBe("here");
  });
});

describe("two readers of the route: the shell and an open record (App.tsx, RecordPanel.tsx)", () => {
  // Both read the address, and one change of it is still one departure: it is guarded once.
  let box: HTMLDivElement;
  let boxRoot: Root;
  let here: string;
  function Panel() {
    const [route] = useRoute();
    return <p>{route.model === "lead" ? "elsewhere" : `field ${route.field || "none"}`}</p>;
  }
  const panel = () => box.textContent ?? "";
  const change = async (to = "#/crm/lead") => {
    await act(async () => {
      location.hash = to;
    });
    await settle();
  };
  /** The one dialog of the shell: a new question takes the place of the one that is open. */
  const oneDialog = () => {
    const asked: string[] = [];
    let open: ((leave: boolean) => void) | null = null;
    nav.ask = (message) => {
      asked.push(message);
      return new Promise((resolve) => (open = resolve));
    };
    const answer = async (leave: boolean) => {
      await act(async () => {
        const resolve = open;
        open = null;
        resolve?.(leave);
      });
      await settle();
    };
    return { asked, answer };
  };

  beforeEach(async () => {
    await act(async () => go({ app: "base", model: "party", id: "one" }));
    here = location.hash;
    box = document.createElement("div");
    document.body.append(box);
    boxRoot = createRoot(box);
    await act(async () => boxRoot.render(<Panel />));
  });
  afterEach(async () => {
    await act(async () => boxRoot.unmount());
    box.remove();
  });

  it("asks once, and Leave and discard goes to the address that was asked for", async () => {
    const { asked, answer } = oneDialog();
    nav.dirty = () => true;
    await change();
    expect(asked).toEqual([UNSAVED]);
    expect(location.hash).toBe(here);
    expect([text(), panel()], "moved before the answer").toEqual(["here", "field none"]);
    await answer(true);
    expect(asked).toEqual([UNSAVED]);
    expect(location.hash).toBe("#/crm/lead");
    expect([text(), panel()]).toEqual(["elsewhere", "elsewhere"]);
  });

  it("Keep editing stays, and the next Back asks again", async () => {
    const { asked, answer } = oneDialog();
    const dirty = vi.fn(() => true);
    nav.dirty = dirty;
    await change();
    await answer(false);
    expect(location.hash).toBe(here);
    expect([text(), panel()]).toEqual(["here", "field none"]);
    await change();
    expect(asked).toEqual([UNSAVED, UNSAVED]);
    expect(location.hash).toBe(here);
    await answer(true);
    expect(location.hash).toBe("#/crm/lead");
    expect([text(), panel()]).toEqual(["elsewhere", "elsewhere"]);
  });

  it("guards the change after a departure too", async () => {
    const { asked, answer } = oneDialog();
    nav.dirty = () => true;
    await change();
    await answer(true);
    await change("#/crm/party");
    expect(asked).toEqual([UNSAVED, UNSAVED]);
    expect(location.hash).toBe("#/crm/lead");
    expect([text(), panel()]).toEqual(["elsewhere", "elsewhere"]);
  });

  it("waits for a save that is on its way, then goes without a question", async () => {
    const { asked } = oneDialog();
    let over!: () => void;
    let saving: Promise<void> | null = new Promise<void>((done) => (over = done));
    nav.dirty = () => !!saving;
    nav.saving = () => saving;
    await change();
    expect(location.hash).toBe(here);
    expect([text(), panel()], "left before the save was over").toEqual(["here", "field none"]);
    await act(async () => {
      saving = null;
      over();
    });
    await settle();
    expect(asked).toEqual([]);
    expect(location.hash).toBe("#/crm/lead");
    expect([text(), panel()]).toEqual(["elsewhere", "elsewhere"]);
  });

  it("asks about two held things in turn, each once", async () => {
    const { asked, answer } = oneDialog();
    await act(async () => setHold(hold));
    await act(async () => setHold2(second));
    await change();
    expect(asked).toEqual([hold.message]);
    await answer(true);
    expect(asked).toEqual([hold.message, second.message]);
    expect(location.hash, "left before the second answer").toBe(here);
    await answer(true);
    expect(asked).toHaveLength(2);
    expect(location.hash).toBe("#/crm/lead");
    expect([text(), panel()]).toEqual(["elsewhere", "elsewhere"]);
  });

  it("both follow a link to another field of the open record (`&field=`)", async () => {
    await change(`${here}&field=email`);
    expect(panel()).toBe("field email");
    await change(`${here}&field=phone`);
    expect(panel()).toBe("field phone");
  });

  it("go() moves both, and a Back that is refused puts back the address it went to", async () => {
    const { answer } = oneDialog();
    await act(async () => go({ app: "base", model: "party", id: "two", field: "email" }));
    expect(panel()).toBe("field email");
    const now = location.hash;
    nav.dirty = () => true;
    await change();
    await answer(false);
    expect(location.hash).toBe(now);
  });
});

describe("leaving what can be saved (U106)", () => {
  const leaveTo = async () => {
    await act(async () => go({ app: "crm", model: "lead" }));
    await settle();
  };
  const unsaved = (saved: boolean) => {
    const save = vi.fn(async () => saved);
    const ask = vi.fn(
      async (_m: string, _l: string, _s: string, _save?: string) => "save" as const,
    );
    nav.ask = ask;
    nav.dirty = () => true;
    nav.save = save;
    return { ask, save };
  };

  it("offers to save and goes on once it is saved", async () => {
    const { ask, save } = unsaved(true);
    await leaveTo();
    expect(ask.mock.calls).toEqual([
      ["Your changes are not saved yet.", "Discard changes", "Keep editing", "Save and continue"],
    ]);
    expect(save).toHaveBeenCalledTimes(1);
    expect(text()).toBe("elsewhere");
  });

  it("stays when the save did not go through", async () => {
    unsaved(false);
    await leaveTo();
    expect(text()).toBe("here");
  });
});

describe("the history around a question (Navigation API)", () => {
  // jsdom has a real history and no Navigation API. This is the part of it that route.ts uses, over
  // jsdom's history: the entries in order, each with a key that it keeps in its state.
  // records.spec.ts goes the same ways in a real browser.
  const RECORD = "#/crm/party?id=one";
  let entries: { key: string; hash: string }[];
  let here: string;
  let open: ((leave: boolean) => void)[];
  let asked: number;
  let untrack: () => void;

  function navigationOverJsdom() {
    const replaceState = history.replaceState.bind(history);
    let made = 0;
    const currentEntry = () => {
      const key = (history.state as { key?: string } | null)?.key;
      const at = entries.findIndex((e) => e.key === here);
      if (key) {
        here = key;
      } else {
        // A new entry: the browser drops what lay ahead and adds it after the one it left.
        here = `entry-${++made}`;
        replaceState({ key: here }, "");
        entries = [...entries.slice(0, at + 1), { key: here, hash: "" }];
      }
      const entry = entries.find((e) => e.key === here)!;
      entry.hash = location.hash;
      return entry;
    };
    // An entry that is replaced keeps its key.
    vi.spyOn(history, "replaceState").mockImplementation((_state, title, url) =>
      replaceState({ key: currentEntry().key }, title, url),
    );
    const at = (key: string) => entries.findIndex((e) => e.key === key);
    vi.stubGlobal("navigation", {
      get currentEntry() {
        return currentEntry();
      },
      entries: () => entries,
      traverseTo(key: string) {
        const moved = new Promise<void>((done) => {
          const steps = at(key) - at(currentEntry().key);
          if (!steps) return done();
          addEventListener("popstate", () => done(), { once: true });
          history.go(steps);
        });
        return { committed: moved, finished: moved };
      },
    });
    currentEntry();
    // It knows of every entry, whether or not route.ts asks.
    const track = () => void currentEntry();
    addEventListener("hashchange", track, true);
    untrack = () => removeEventListener("hashchange", track, true);
  }
  /** The addresses in the history, and which of them is the current one. */
  const places = () => {
    const now = navigation.currentEntry!.key;
    return entries.map((e) => (e.key === now ? `> ${e.hash}` : e.hash));
  };
  const wait = () =>
    act(async () => {
      await new Promise((done) => setTimeout(done, 30));
    });
  const press = async (move: () => void) => {
    await act(async () => move());
    await wait();
  };
  const answer = (leave: boolean) => press(() => open.pop()!(leave));
  /** Back to an entry without the page hearing of it (made up: its `hashchange` is dropped). */
  const unheardBack = async () => {
    addEventListener("hashchange", (e) => e.stopImmediatePropagation(), {
      capture: true,
      once: true,
    });
    await press(() => history.back());
  };

  beforeEach(async () => {
    entries = [];
    here = "";
    open = [];
    asked = 0;
    navigationOverJsdom();
    nav.ask = () => {
      asked++;
      return new Promise((resolve) => open.push(resolve));
    };
    await press(() => (location.hash = "#/product/product"));
    await press(() => (location.hash = "#/crm/lead"));
    await press(() => (location.hash = RECORD));
    entries = entries.slice(-3);
    expect(places()).toEqual(["#/product/product", "#/crm/lead", `> ${RECORD}`]);
    nav.dirty = () => true;
  });
  afterEach(() => {
    untrack();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("after Leave and discard the next Back goes to the page before, not to the record", async () => {
    await press(() => history.back());
    expect(asked).toBe(1);
    expect(places(), "the question changed the history").toEqual([
      "#/product/product",
      "#/crm/lead",
      `> ${RECORD}`,
    ]);
    expect(text(), "moved before the answer").toBe("here");
    await answer(true);
    expect(places()).toEqual(["#/product/product", "> #/crm/lead", RECORD]);
    expect(text()).toBe("elsewhere");
    nav.dirty = null;
    await press(() => history.back());
    expect(places()).toEqual(["> #/product/product", "#/crm/lead", RECORD]);
    expect(asked).toBe(1);
  });

  it("after Keep editing the next Back asks about the same page again", async () => {
    await press(() => history.back());
    await answer(false);
    expect(places()).toEqual(["#/product/product", "#/crm/lead", `> ${RECORD}`]);
    await press(() => history.back());
    expect(asked).toBe(2);
    await answer(true);
    expect(places()).toEqual(["#/product/product", "> #/crm/lead", RECORD]);
  });

  it("a jump over two entries comes back to the record and then goes the whole way", async () => {
    await press(() => history.go(-2));
    expect(places()).toEqual(["#/product/product", "#/crm/lead", `> ${RECORD}`]);
    await answer(true);
    expect(places()).toEqual(["> #/product/product", "#/crm/lead", RECORD]);
    expect(asked).toBe(1);
  });

  it("a link adds one entry, also when the person leaves", async () => {
    await press(() => (location.hash = "#/crm/lead?view=kanban"));
    const before = ["#/product/product", "#/crm/lead"];
    expect(places()).toEqual([...before, `> ${RECORD}`, "#/crm/lead?view=kanban"]);
    await answer(true);
    expect(places()).toEqual([...before, RECORD, "> #/crm/lead?view=kanban"]);
    expect(asked).toBe(1);
  });

  it("shows the page when the browser already stands there after Leave and discard", async () => {
    await press(() => history.back());
    await unheardBack();
    expect(places()).toEqual(["#/product/product", "> #/crm/lead", RECORD]);
    expect(asked).toBe(1);
    await answer(true);
    expect(places()).toEqual(["#/product/product", "> #/crm/lead", RECORD]);
    expect.soft(text(), "the page of before is still on screen").toBe("elsewhere");
    // The changes on this page are new ones: leaving it is a new question.
    await press(() => history.back());
    expect.soft(asked, "left without a question").toBe(2);
    expect(places()).toEqual(["#/product/product", "> #/crm/lead", RECORD]);
  });

  it("after leaving for an earlier entry of the same record the next Back asks", async () => {
    nav.dirty = null;
    await press(() => (location.hash = "#/crm/lead"));
    await press(() => (location.hash = RECORD));
    nav.dirty = () => true;
    // Two quick Backs in Chrome end like this: the question is about the record's other entry.
    await unheardBack();
    await press(() => history.back());
    expect(asked).toBe(1);
    // The address is the same on both entries, so no `hashchange` follows the answer.
    await answer(true);
    const there = ["#/product/product", "#/crm/lead", `> ${RECORD}`, "#/crm/lead", RECORD];
    expect(places()).toEqual(there);
    await press(() => history.back());
    expect.soft(asked, "left without a question").toBe(2);
    expect(places()).toEqual(there);
  });

  it("Back while a save is on its way goes to the page before once it is over", async () => {
    let over!: () => void;
    let saving: Promise<void> | null = new Promise<void>((done) => (over = done));
    nav.dirty = () => !!saving;
    nav.saving = () => saving;
    await press(() => history.back());
    expect(places()).toEqual(["#/product/product", "#/crm/lead", `> ${RECORD}`]);
    await press(() => {
      saving = null;
      over();
    });
    expect(places()).toEqual(["#/product/product", "> #/crm/lead", RECORD]);
    expect(asked).toBe(0);
  });

  it("go() during the way back to the record waits until it is there", async () => {
    await act(async () => {
      history.back();
      // The save of a new record is over in that moment and puts the record in the address.
      await new Promise<void>((done) =>
        addEventListener("hashchange", () => done(), { once: true }),
      );
      nav.dirty = null;
      go({ app: "crm", model: "party", id: "saved" }, { replace: true });
    });
    await wait();
    expect(places()).toEqual(["#/product/product", "#/crm/lead", "> #/crm/party?id=saved"]);
  });
});
