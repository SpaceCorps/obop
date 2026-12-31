// @vitest-environment jsdom
// After a write every column of a board asks for its cards again, each by itself, and keeps the old
// ones until its answer arrives. A card that moved must not be shown in its new column and still in
// the old one, whichever of the two answers first.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { Command, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { KanbanView } from "./KanbanView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const revoke: Command = {
  id: "request.revoke",
  description: "revoke",
  needs_approval: false,
  field: "state",
  from: "sent",
  to: "revoked",
};
const model: ModelMeta = {
  name: "request",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    {
      name: "title",
      kind: "text",
      description: "",
      class: "none",
      personal_data: false,
      required: true,
    },
    {
      name: "state",
      kind: "select",
      description: "",
      class: "none",
      personal_data: false,
      required: true,
      options: ["sent", "revoked"],
    },
  ],
  actions: [revoke],
};
const modules: ModuleMeta[] = [{ id: "sign", name: "Sign", models: [model] }];

/** A column's request for its cards, held until the test answers it. */
type Held = { column: string; answer: () => void };

let container: HTMLDivElement;
let root: Root;
/** Where the one card is on the server, and whether the counts are answered at once. */
let cardState: string;
let countsAnswer: boolean;
let held: Held[];

const card = () => ({ id: "c1", title: "Agreement", state: cardState }) as Row;
const reply = (value: unknown) => new Response(JSON.stringify({ value }));

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  cardState = "sent";
  countsAnswer = true;
  held = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown, init?: RequestInit) => {
      const body = typeof init?.body === "string" ? JSON.parse(init.body) : {};
      if (String(url).includes("/api/request/revoke")) {
        cardState = "revoked";
        return reply(card());
      }
      if (body.aggregate) {
        const groups = [{ key: { state: cardState }, count: 1, measures: {} }];
        return countsAnswer ? reply({ groups, total: 1 }) : new Promise<Response>(() => {});
      }
      const column = body.filter?.find((f: { field: string }) => f.field === "state")?.value;
      if (column === undefined) return reply({ rows: [card()], total: 1 });
      // The server reads when it is asked; the answer is delivered when the test says so.
      const rows = column === cardState ? [card()] : [];
      return new Promise<Response>((resolve) =>
        held.push({ column, answer: () => resolve(reply({ rows, total: rows.length })) }),
      );
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const column = (name: "sent" | "revoked") =>
  container.querySelector<HTMLElement>(`section[data-col="${name === "sent" ? 0 : 1}"]`)!;
/** The columns that show the card. */
const shownIn = () =>
  (["sent", "revoked"] as const).filter((c) => column(c)?.querySelector('[data-card="c1"]'));

/** Give one column its answer and let it be drawn. */
async function answer(name: string) {
  const request = held.findIndex((h) => h.column === name);
  expect(request, `${name} was asked`).toBeGreaterThanOrEqual(0);
  const [asked] = held.splice(request, 1);
  await act(async () => {
    asked!.answer();
    await new Promise((r) => setTimeout(r, 0));
  });
}

/**
 * Draw the board with the card in Sent, then revoke it from the card's menu. With `lateCounts` the
 * counts asked after the write are never answered, so the heads keep the numbers from before it.
 */
async function revokeTheCard(lateCounts = false) {
  const props: ViewProps = {
    model,
    title: "Requests",
    fields: model.fields,
    rows: [],
    server: { filter: [], order: [] },
    state: { ...emptyState(), group: ["state"] },
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: 1,
    fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
    canDelete: true,
    setDialog: () => {},
    newWith: () => {},
    drill: () => {},
  };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={vi.fn() as never}
        confirm={async () => true}
        linkFor={() => null}
      >
        <KanbanView {...props} />
      </DataProvider>,
    );
  });
  await vi.waitFor(() => expect(held).toHaveLength(2));
  await answer("sent");
  await answer("revoked");
  await vi.waitFor(() => expect(shownIn()).toEqual(["sent"]));
  await act(async () =>
    column("sent").querySelector<HTMLButtonElement>('[data-card="c1"] .kmore-btn')!.click(),
  );
  const item = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find(
    (b) => b.textContent === "Revoked",
  );
  countsAnswer = !lateCounts;
  await act(async () => item!.click());
  // The write is done: both columns are asked again.
  await vi.waitFor(() => expect(held).toHaveLength(2));
}

/** Watch every drawing of the board and keep the most columns that showed the card at once. */
function watchColumns() {
  const seen = { most: 0 };
  const watch = new MutationObserver(() => (seen.most = Math.max(seen.most, shownIn().length)));
  watch.observe(container, { subtree: true, childList: true });
  return { seen, stop: () => watch.disconnect() };
}

describe("a card that moves while the columns are asked again", () => {
  it("leaves the old column as soon as the new one shows it", async () => {
    await revokeTheCard();
    const { seen, stop } = watchColumns();
    await answer("revoked");
    await vi.waitFor(() => expect(shownIn()).toContain("revoked"));
    expect(shownIn()).toEqual(["revoked"]);
    await answer("sent");
    expect(shownIn()).toEqual(["revoked"]);
    stop();
    expect(seen.most).toBe(1);
  });

  it("is never in two columns when the old column answers first", async () => {
    await revokeTheCard();
    const { seen, stop } = watchColumns();
    await answer("sent");
    await answer("revoked");
    await vi.waitFor(() => expect(shownIn()).toEqual(["revoked"]));
    stop();
    expect(seen.most).toBe(1);
  });

  it("does not offer to load more in the column it left, while that column still waits", async () => {
    // Sent still says it holds one card, and it shows none: that is not a card to load.
    await revokeTheCard(true);
    await answer("revoked");
    expect(column("sent").getAttribute("aria-label")).toBe("Sent, 1 card");
    expect(column("sent").querySelector("button.kmore")).toBeNull();
  });
});
