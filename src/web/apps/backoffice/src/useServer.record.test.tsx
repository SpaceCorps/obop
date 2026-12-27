// @vitest-environment jsdom
// useRecord (useServer.ts) mounted for real with a fake server (docs/ISSUES.md D15b): a `get` that
// finds nothing must reach `remember()` as "nothing" (null), so the row of a deleted record is
// forgotten and never shown again while a later `get` of the same record is on its way. The
// sequence: a record opened by its address is seen; it is deleted elsewhere and, after a write, its
// `get` finds nothing; another missing record is opened; the first is opened again with its `get`
// held. Nothing old may show. A glue that passed `row ?? undefined` to remember() showed the old row.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "./api.ts";
import { DataProvider, useData } from "./data.tsx";
import { backoff } from "./net.ts";
import { useRecord, useAskAgainAfterClose } from "./useServer.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const MODEL = "thing";
const OTHER = "other";
const A: Row = { id: "a", title: "Old A" };

const field = (name: string, kind: string, extra: object = {}) =>
  ({ name, label: name, kind, required: false, ...extra }) as unknown as FieldMeta;
const model = (name: string, fields: FieldMeta[]) =>
  ({ name, label: name, fields, actions: [] }) as unknown as ModelMeta;
const MODULES = [
  {
    id: "m",
    label: "M",
    models: [
      model(MODEL, [
        field("title", "text", { required: true }),
        field("other_id", "ref", { to: OTHER }),
      ]),
      model(OTHER, [field("title", "text", { required: true })]),
    ],
  },
] as unknown as ModuleMeta[];

/** What the fake server holds, and the `get`s it holds back until released. */
let records: Map<string, Row>;
let held: Map<string, () => void>;
let holdNext: string | null;
/** Paths asked for, in order. */
let asked: string[];
let others: Row[];
let down: boolean;
/** The status every `get` answers while set. */
let refused: number | null;

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

function fakeServer() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).split("?")[0]!;
      asked.push(path);
      if (down) throw new TypeError("offline");
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      if (path === `/api/${MODEL}/get`) {
        if (refused) return json({ error: "refused" }, refused);
        if (holdNext === body.id) {
          holdNext = null;
          await new Promise<void>((resolve) => held.set(body.id, resolve));
        }
        const row = records.get(body.id);
        return row ? json({ value: row }) : json({ error: `no ${MODEL} ${body.id}` }, 400);
      }
      if (path === `/api/${OTHER}/search`)
        return json({ value: { rows: others, total: others.length } });
      // Lists and searches the store may ask for: nothing on screen.
      return json({ value: { rows: [], total: 0 } });
    }),
  );
}

let shown: Row | null | undefined;
let data: ReturnType<typeof useData> | null;

function Probe({ id, onScreen }: { id: string; onScreen: Row[] }) {
  data = useData();
  shown = useRecord(MODEL, id, onScreen);
  useAskAgainAfterClose(MODEL, id);
  return null;
}

let container: HTMLDivElement;
let root: Root;

async function open(id: string, onScreen: Row[] = []) {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={MODULES}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Probe id={id} onScreen={onScreen} />
      </DataProvider>,
    );
  });
}

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));

beforeEach(() => {
  records = new Map([[A.id, A]]);
  held = new Map();
  holdNext = null;
  asked = [];
  others = [{ id: "o1", title: "One" }];
  down = false;
  refused = null;
  backoff.delays = [];
  shown = undefined;
  data = null;
  fakeServer();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("useRecord and remember (D15b)", () => {
  it("never brings back the row of a record whose get found nothing", async () => {
    // Opened by its address and seen.
    await open("a");
    await settle();
    expect(shown).toEqual(A);

    // Deleted elsewhere; after a write its get is asked again and finds nothing.
    records.delete("a");
    await act(async () => {
      await data!.changed(MODEL);
    });
    await settle();
    expect(shown).toBeNull();

    // Another record that is not there.
    await open("b");
    await settle();
    expect(shown).toBeNull();

    // The first one again, its get held: nothing is known of it, so nothing old is shown.
    holdNext = "a";
    await open("a");
    await settle();
    expect(held.has("a")).toBe(true);
    expect(shown).toBeUndefined();

    held.get("a")!();
    await settle();
    expect(shown).toBeNull();
  });
});

describe("an open record is read from the server (U149)", () => {
  const stale: Row = { id: "a", title: "Stale" };

  it("shows the row on screen until the get answers, then the answer", async () => {
    records.set("a", { id: "a", title: "Fresh" });
    holdNext = "a";
    await open("a", [stale]);
    await settle();
    expect(shown).toEqual(stale);
    held.get("a")!();
    await settle();
    expect(shown).toEqual({ id: "a", title: "Fresh" });
  });

  it("keeps the row on screen when the server cannot be reached", async () => {
    down = true;
    await open("a", [stale]);
    await settle();
    expect(asked).toContain(`/api/${MODEL}/get`);
    expect(shown).toEqual(stale);
  });

  it("keeps the row on screen when the session has ended or the server is busy", async () => {
    for (const status of [401, 429, 500]) {
      refused = status;
      await open("");
      await open("a", [stale]);
      await settle();
      expect(shown).toEqual(stale);
    }
  });

  it("keeps a record that is not on screen when it cannot be read again", async () => {
    await open("a");
    await settle();
    expect(shown).toEqual(A);
    // The window comes back after the network or the session is gone: the panel and its draft stay.
    for (const fail of [() => (down = true), () => ((down = false), (refused = 401))]) {
      fail();
      asked = [];
      await act(async () => data!.refreshAll());
      await settle();
      expect(asked).toContain(`/api/${MODEL}/get`);
      expect(shown).toEqual(A);
    }
  });

  it("says a record it never read is missing, whatever the refusal", async () => {
    refused = 401;
    await open("a");
    await settle();
    expect(shown).toBeNull();
  });

  it("shows nothing when the record on screen is gone", async () => {
    records.delete("a");
    await open("a", [stale]);
    await settle();
    expect(shown).toBeNull();
  });

  it("takes a newer row of the list over the answer it has", async () => {
    await open("a", [stale]);
    await settle();
    expect(shown).toEqual(A);
    const newer: Row = { id: "a", title: "Newer" };
    await open("a", [newer]);
    await settle();
    expect(shown).toEqual(newer);
  });
});

describe("askAgain (U149)", () => {
  it("reads the model, the models it references and the server queries again, at most once in a few seconds", async () => {
    await open("");
    await act(async () => {
      data!.store.peek(MODEL);
      data!.store.peek(OTHER);
    });
    await settle();
    const before = data!.mutations;
    asked = [];
    await act(async () => data!.askAgain(MODEL));
    await settle();
    expect(data!.mutations).toBe(before + 1);
    expect(asked).toContain(`/api/${MODEL}/search`);
    expect(asked).toContain(`/api/${OTHER}/search`);
    asked = [];
    await act(async () => data!.askAgain(MODEL));
    await settle();
    expect(data!.mutations).toBe(before + 1);
    expect(asked).toEqual([]);
  });

  it("is asked when the record panel is closed", async () => {
    await open("a", [A]);
    await settle();
    const before = data!.mutations;
    await open("");
    await settle();
    expect(data!.mutations).toBe(before + 1);
  });

  it("reads again on focus when what is shown is old, not right away", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      await open("");
      await act(async () => void data!.store.peek(OTHER));
      await settle();
      const before = data!.mutations;
      asked = [];
      await act(async () => void window.dispatchEvent(new Event("focus")));
      await settle();
      expect(data!.mutations).toBe(before);
      vi.setSystemTime(Date.now() + 11_000);
      await act(async () => void window.dispatchEvent(new Event("focus")));
      await settle();
      expect(data!.mutations).toBe(before + 1);
      expect(asked).toContain(`/api/${OTHER}/search`);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not read again on focus while the connection is known to be gone", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      await open("");
      await settle();
      const before = data!.mutations;
      asked = [];
      vi.setSystemTime(Date.now() + 11_000);
      await act(async () => void window.dispatchEvent(new Event("offline")));
      await act(async () => void window.dispatchEvent(new Event("focus")));
      await settle();
      expect(data!.mutations).toBe(before);
      expect(asked).toEqual([]);
      await act(async () => void window.dispatchEvent(new Event("online")));
      await act(async () => void window.dispatchEvent(new Event("focus")));
      await settle();
      expect(data!.mutations).toBe(before + 1);
    } finally {
      window.dispatchEvent(new Event("online"));
      vi.useRealTimers();
    }
  });

  it("looks once for a referenced record that is not among the cached rows", async () => {
    await open("");
    await act(async () => void data!.store.peek(OTHER));
    await settle();
    others = [...others, { id: "o2-new-record", title: "Two" }];
    asked = [];
    await act(async () => void data!.refText(OTHER, "o2-new-record"));
    await settle();
    expect(data!.refText(OTHER, "o2-new-record")).toBe("Two");
    asked = [];
    await act(async () => void data!.refText(OTHER, "gone-record-id"));
    await settle();
    await act(async () => void data!.refText(OTHER, "gone-record-id"));
    await settle();
    expect(asked.filter((p) => p === `/api/${OTHER}/search`)).toHaveLength(1);
  });
});
