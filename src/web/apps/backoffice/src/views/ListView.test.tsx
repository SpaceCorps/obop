// @vitest-environment jsdom
// The list view, mounted (lane L2): a click anywhere in a row opens that row's record (a ref's words
// included), a cell that can change waits a moment for a double-click, which edits it in place, and
// the footer adds up only the columns that add up.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { formatDate, instantShort } from "../format.ts";
import { emptyState } from "../query.ts";
import { ListView } from "./ListView.tsx";
import type { ViewProps } from "./types.ts";

/** The files the list saved, instead of a download. */
const saved = vi.hoisted(() => [] as string[]);
vi.mock("../format.ts", async (original) => ({
  ...(await original<typeof import("../format.ts")>()),
  download: (_name: string, text: string) => {
    saved.push(text);
    return true;
  },
}));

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
const model: ModelMeta = {
  name: "deal",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    field("title", { required: true }),
    field("customer_id", { kind: "ref", to: "party" }),
    field("amount_minor", { kind: "money" }),
    field("unit_price_minor", { kind: "money" }),
    field("level", { kind: "number" }),
  ],
  actions: [],
};
const party: ModelMeta = {
  name: "party",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [field("name", { required: true })],
  actions: [],
};
const modules: ModuleMeta[] = [
  { id: "deals", name: "Deals", models: [model] },
  { id: "base", name: "Contacts", models: [party] },
];
const rows: Row[] = [
  {
    id: "d1",
    title: "First deal",
    customer_id: "p1",
    amount_minor: 1000,
    unit_price_minor: 5,
    level: 3,
  },
  {
    id: "d2",
    title: "Second deal",
    customer_id: "p1",
    amount_minor: 250,
    unit_price_minor: 5,
    level: 4,
  },
];

let container: HTMLDivElement;
let root: Root;
let onOpen: ReturnType<typeof vi.fn>;

async function mount(over: Partial<ViewProps> = {}, m: ModelMeta = model, mods = modules) {
  const props: ViewProps = {
    model: m,
    title: "Deal",
    fields: m.fields,
    rows,
    state: emptyState(),
    setState: () => {},
    selectedId: "",
    onOpen: onOpen as never,
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: rows.length,
    fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
    canDelete: true,
    setDialog: () => {},
    newWith: () => {},
    drill: () => {},
    ...over,
  };
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={mods}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={(name, o) => `#/x/${name}?id=${o?.id ?? ""}`}
      >
        <ListView {...props} />
      </DataProvider>,
    );
  });
}

const rowOf = (title: string) =>
  [...container.querySelectorAll<HTMLTableRowElement>("tbody tr")].find((r) =>
    r.textContent?.includes(title),
  )!;
const click = (el: Element, detail = 1) =>
  act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail }));
  });

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "EUR" });
  localStorage.clear();
  saved.length = 0;
  onOpen = vi.fn();
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () =>
        new Response(
          JSON.stringify({ value: { rows: [{ id: "p1", name: "Baumann Bau" }], total: 1 } }),
        ),
    ),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("a record under another in the list", () => {
  const page: ModelMeta = {
    ...model,
    name: "page",
    fields: [field("title", { required: true }), field("parent_id", { kind: "ref", to: "page" })],
  };
  const mods: ModuleMeta[] = [{ id: "wiki", name: "Wiki", models: [page] }];
  const pages: Row[] = [
    { id: "a", title: "Workshop guide" },
    { id: "b", title: "Assembly checklist", parent_id: "a" },
  ];

  it("has its own name apart from the parents, so a long path keeps it", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ value: { rows: pages, total: 2 } }))),
    );
    await mount({ rows: pages, total: 2 }, page, mods);
    const [top, under] = [...container.querySelectorAll("tbody td.titlecol .rowtitle")];
    expect(top!.classList.contains("path")).toBe(false);
    expect(under!.textContent).toBe("Workshop guide / Assembly checklist");
    expect(under!.querySelector(".leaf")!.textContent).toBe("Assembly checklist");
    expect(under!.getAttribute("title")).toBe("Workshop guide / Assembly checklist");
  });
});

describe("a click in the list", () => {
  it("on a ref's words opens the row's record, and the link is not followed", async () => {
    await mount({ canUpdate: false });
    const label = rowOf("Second deal").querySelector(".reftext-label")!;
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 });
    await act(async () => void label.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(true);
    expect(onOpen).toHaveBeenCalledWith("d2");
  });

  it("on the title opens the record at once, also for a person who may edit", async () => {
    await mount();
    await click(rowOf("First deal").querySelector("td[data-c='1']")!);
    expect(onOpen).toHaveBeenCalledWith("d1");
  });

  it("on a cell that can change waits for a second click, which edits it in place", async () => {
    vi.useFakeTimers();
    await mount();
    const cell = rowOf("First deal").querySelector("td[data-f='level']")!;
    await click(cell, 1);
    expect(onOpen).not.toHaveBeenCalled();
    await click(cell, 2);
    await act(async () => void vi.advanceTimersByTime(400));
    expect(onOpen).not.toHaveBeenCalled();
    expect(container.querySelector("td.editing input")).not.toBeNull();
    // A single click opens the record once the moment has passed.
    await click(rowOf("Second deal").querySelector("td[data-f='level']")!, 1);
    await act(async () => void vi.advanceTimersByTime(400));
    expect(onOpen).toHaveBeenCalledWith("d2");
  });
});

describe("the footer", () => {
  it("adds up the amount, not a unit price or a level", async () => {
    await mount();
    const foot = (f: string) =>
      container.querySelector(`tfoot td[data-f="${f}"]`)?.textContent ?? null;
    expect(foot("amount_minor")).toBe("€12.50");
    expect(foot("unit_price_minor")).toBe("");
    expect(foot("level")).toBe("");
  });

  it("is not there when nothing adds up", async () => {
    const plain: ModelMeta = { ...model, fields: [model.fields[0]!, model.fields[4]!] };
    await mount({}, plain);
    expect(container.querySelector("tfoot")).toBeNull();
  });

  it("says how much of it was refunded or cancelled (U014)", async () => {
    const sale: ModelMeta = {
      name: "sale",
      description: "",
      can_create: true,
      can_update: true,
      can_delete: true,
      fields: [
        field("title", { required: true }),
        field("state", {
          kind: "select",
          governed: true,
          options: ["draft", "paid", "refunded", "cancelled"],
        }),
        field("total", { kind: "money" }),
      ],
      actions: [],
    };
    const sales: Row[] = [
      { id: "s1", title: "A", state: "paid", total: 533620 },
      { id: "s2", title: "B", state: "refunded", total: 9980 },
      { id: "s3", title: "C", state: "cancelled", total: 0 },
    ];
    await mount({ rows: sales, total: 3 }, sale, [{ id: "till", name: "Till", models: [sale] }]);
    const foot = container.querySelector('tfoot td[data-f="total"]')!;
    expect(foot.textContent).toBe("€5,436.00of which refunded €99.80");
  });

  it("writes a German participle state in lower case inside the sentence", async () => {
    provideCatalogue("de", { "of which {state}": "davon {state}" });
    await setLanguage("de", false);
    const sale: ModelMeta = {
      name: "sale",
      description: "",
      can_create: true,
      can_update: true,
      can_delete: true,
      fields: [
        field("title", { required: true }),
        field("state", {
          kind: "select",
          governed: true,
          options: ["paid", "cancelled"],
          option_labels: { cancelled: { de: "Storniert" } },
        }),
        field("total", { kind: "money" }),
      ],
      actions: [],
    };
    const sales: Row[] = [
      { id: "s1", title: "A", state: "paid", total: 533620 },
      { id: "s2", title: "B", state: "cancelled", total: 9980 },
    ];
    await mount({ rows: sales, total: 2 }, sale, [{ id: "till", name: "Till", models: [sale] }]);
    const foot = container.querySelector('tfoot td[data-f="total"]')!;
    expect(foot.textContent).toContain("davon storniert");
  });
});

describe("totals in several currencies", () => {
  const inCurrencies = (currencies: string[]): Row[] =>
    currencies.map((currency, i) => ({
      id: `m${i}`,
      title: `Deal ${i}`,
      customer_id: "p1",
      currency,
      amount_minor: 100,
    }));
  const cell = () => container.querySelector<HTMLElement>('tfoot td[data-f="amount_minor"]')!;
  const lines = (within: HTMLElement) =>
    [...within.querySelectorAll<HTMLElement>(".sums > span:not(.sr-only)")].map((s) =>
      s.textContent!.replace(/\u00a0/g, " "),
    );

  it("shows both of two", async () => {
    await mount({ rows: inCurrencies(["EUR", "SEK"]) });
    expect(lines(cell())).toEqual(["€1.00", "SEK 1.00"]);
    expect(cell().querySelector("button")).toBeNull();
  });

  it("shows the company's of eight on one line, and the others when asked", async () => {
    await setInstanceDefaults({ currency: "SEK" });
    const eight = ["EUR", "EUR", "GBP", "DKK", "SEK", "PLN", "USD", "CHF", "JPY"];
    await mount({ rows: inCurrencies(eight) });
    expect(lines(cell())).toEqual(["SEK 1.00"]);
    // Out of sight is not gone: every subtotal stays in the text of the cell.
    expect(cell().textContent).toContain("€2.00");
    expect(cell().textContent).toContain("CHF");
    const more = cell().querySelector<HTMLButtonElement>("button")!;
    expect(more.textContent).toBe("+7 more currencies");
    expect(more.getAttribute("aria-expanded")).toBe("false");
    await click(more);
    expect(lines(cell())).toHaveLength(8);
    expect(more.textContent).toBe("Show fewer");
    expect(more.getAttribute("aria-expanded")).toBe("true");
  });

  it("folds them in the head of a group too, without folding the group", async () => {
    await mount({
      rows: inCurrencies(["EUR", "SEK", "NOK"]),
      state: { ...emptyState(), group: ["customer_id"] },
    });
    const head = container.querySelector<HTMLElement>("tbody tr.ghead td.agg")!;
    expect(lines(head)).toEqual(["€1.00"]);
    const shown = container.querySelectorAll("tbody tr").length;
    await click(head.querySelector("button")!);
    expect(lines(head)).toHaveLength(3);
    expect(container.querySelectorAll("tbody tr")).toHaveLength(shown);
  });
});

describe("the CSV export", () => {
  // Twelve text fields: far more than a list 1200 px wide has room for.
  const wide: ModelMeta = {
    ...model,
    fields: Array.from({ length: 12 }, (_, i) => field(`column_${i + 1}`, {})),
  };
  const wideRows: Row[] = [{ id: "w1", column_1: "a", column_12: "z" }];
  const exportAll = async () => {
    await mount(
      {
        model: wide,
        fields: wide.fields,
        rows: wideRows,
        total: 1,
        fetchAll: async () => ({ rows: wideRows, total: 1, truncated: false, cancelled: false }),
      },
      wide,
    );
    await click(
      [...container.querySelectorAll("button")].find(
        (b) => b.getAttribute("aria-label") === "Export all as CSV",
      )!,
    );
    return saved[0]!.replace(/^\uFEFF/, "").split("\r\n");
  };

  it("has every column of the list, also those the window has no room for", async () => {
    const lines = await exportAll();
    // The list itself cannot show them all.
    expect(container.querySelectorAll("thead th").length).toBeLessThan(12);
    expect(lines[0]!.split(",")).toHaveLength(12);
    expect(lines[1]).toBe("a,,,,,,,,,,,z");
  });

  it("has the columns the person chose, when they chose some", async () => {
    localStorage.setItem("obop-list-cols:deal", JSON.stringify(["column_3", "column_1"]));
    expect(await exportAll()).toEqual(["Column 3,Column 1", ",a", ""]);
  });
});

describe("the ticked records", () => {
  const tick = () => click(rowOf("First deal").querySelector("td[data-c='0'] input")!);
  const bar = () => container.querySelector(".bulkbar")?.textContent ?? "";

  it("are let go when the search changes, so Delete cannot reach rows no one sees", async () => {
    await mount();
    await tick();
    expect(bar()).toContain("1 selected");
    await mount({ state: { ...emptyState(), facets: [{ op: "bool", f: "level", v: true }] } });
    expect(container.querySelector(".bulkbar")).toBeNull();
  });

  it("stay when only the order changes", async () => {
    await mount();
    await tick();
    await mount({ state: { ...emptyState(), sort: { f: "title", dir: "desc" } } });
    expect(bar()).toContain("1 selected");
  });
});

describe("the actions of the ticked records", () => {
  const orders: ModelMeta = {
    ...model,
    fields: [
      field("title"),
      field("level", { kind: "number" }),
      field("state", { kind: "select", options: ["draft", "done", "cancelled"] }),
      field("done", { kind: "bool" }),
    ],
    actions: (["finish", "cancel"] as const).map((name) => ({
      id: `deal.${name}`,
      description: "",
      needs_approval: false,
      field: "state",
      from: "draft",
      to: name === "finish" ? "done" : "cancelled",
    })),
  };

  it("offers the others in a menu of its own rows, behind a button of the bar's size", async () => {
    await mount({ rows: rows.map((r) => ({ ...r, state: "draft" })) }, orders);
    await click(rowOf("First deal").querySelector("td[data-c='0'] input")!);
    const bar = container.querySelector(".bulkbar")!;
    const buttons = [...bar.querySelectorAll<HTMLButtonElement>("button")];
    const more = buttons.find((b) => b.textContent === "Actions")!;
    expect(more.className).toBe("btn small");
    expect(buttons.find((b) => b.textContent === "Set…")!.className).toBe("btn small");
    await click(more);
    const items = [...bar.querySelectorAll<HTMLButtonElement>(".menu-list > button")];
    expect(items.map((b) => [b.textContent, b.className])).toEqual([
      ["Cancel 1", "menu-item danger"],
    ]);
  });
});

describe("Edit in list", () => {
  const button = (name: string) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent!.trim() === name);

  it("says what it does while it is on, and ends with Done", async () => {
    await mount();
    expect(container.textContent).not.toContain("Click a cell to change it in place");
    await click(button("Edit in list")!);
    expect(container.textContent).toContain(
      "Click a cell to change it in place; the first column opens the record",
    );
    expect(rowOf("First deal").querySelector("td[data-f='level']")!.className).toContain(
      "editable",
    );
    await click(button("Done")!);
    expect(button("Edit in list")).toBeTruthy();
    expect(container.textContent).not.toContain("Click a cell to change it in place");
  });
});

describe("Set... on the ticked records", () => {
  it("offers no field the system fills in", async () => {
    const stock: ModelMeta = {
      ...model,
      fields: [
        field("title"),
        field("below_reorder", { kind: "bool", computed: true }),
        field("settled", { kind: "bool", readonly: true }),
      ],
    };
    await mount({}, stock);
    await click(rowOf("First deal").querySelector("td[data-c='0'] input")!);
    expect(container.querySelector(".bulkbar")!.textContent).not.toContain("Set…");
  });

  it("offers a yes/no a person may write", async () => {
    const todo: ModelMeta = { ...model, fields: [field("title"), field("done", { kind: "bool" })] };
    await mount({}, todo);
    await click(rowOf("First deal").querySelector("td[data-c='0'] input")!);
    expect(container.querySelector(".bulkbar")!.textContent).toContain("Set…");
  });
});

describe("a card on a phone", () => {
  beforeEach(() =>
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: q.includes("max-width"),
      addEventListener() {},
      removeEventListener() {},
    })),
  );
  const cards = () => [...container.querySelectorAll(".lc-meta")].map((e) => e.textContent);

  it("joins the start time to the date, names a later date and writes no seconds", async () => {
    const visit: ModelMeta = {
      ...model,
      fields: [
        field("title", { required: true }),
        field("day", { kind: "date", required: true }),
        field("start_minute", { kind: "number", ui: { display: "time_of_day" } }),
        field("starts", { kind: "datetime" }),
        field("sent_on", { kind: "date" }),
      ],
      ui: { title: "{title}", subtitle: "{day} · {sent_on} · {starts}" },
    };
    const starts = "2027-02-22T17:00:00Z";
    await mount(
      {
        rows: [
          {
            id: "v1",
            title: "Fit",
            day: "2026-11-26",
            start_minute: 570,
            sent_on: "2026-12-24",
            starts,
          },
        ],
      },
      visit,
    );
    const short = instantShort(starts)!.text;
    expect(cards()).toEqual([
      `${formatDate("2026-11-26")}, 09:30 · Sent on ${formatDate("2026-12-24")} · Starts ${short}`,
    ]);
    expect(cards()[0]).not.toContain(":00:00");
  });

  it("says which number is which and groups its digits", async () => {
    const stock: ModelMeta = {
      ...model,
      fields: [field("title", { required: true }), field("reorder_level", { kind: "number" })],
    };
    await mount({ rows: [{ id: "s1", title: "Bolt", reorder_level: 1250 }] }, stock);
    expect(cards()).toEqual(["Reorder level 1,250"]);
  });

  it("says both places a stock move goes between, as the package writes it", async () => {
    const location: ModelMeta = { ...party, name: "inventory_location" };
    const move: ModelMeta = {
      ...model,
      name: "inventory_move",
      fields: [
        field("reference"),
        field("from_location_id", { kind: "ref", to: "inventory_location" }),
        field("to_location_id", { kind: "ref", to: "inventory_location" }),
      ],
      ui: {
        title: "{reference}",
        list: ["reference", "from_location_id", "to_location_id"],
        subtitle:
          "{from_location_id} → {to_location_id} | → {to_location_id} | {from_location_id} →",
      },
    };
    const places = [
      { id: "a", name: "Shelf A1" },
      { id: "s", name: "Shop floor" },
    ];
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () => new Response(JSON.stringify({ value: { rows: places, total: places.length } })),
      ),
    );
    await mount(
      {
        rows: [
          { id: "m1", reference: "MV-1", from_location_id: "a", to_location_id: "s" },
          { id: "m2", reference: "MV-2", to_location_id: "a" },
          { id: "m3", reference: "MV-3", from_location_id: "s" },
        ],
      },
      move,
      [{ id: "inventory", name: "Inventory", models: [move, location] }],
    );
    await vi.waitFor(() =>
      expect(cards()).toEqual(["Shelf A1 → Shop floor", "→ Shelf A1", "Shop floor →"]),
    );
  });

  it("keeps the fields where the line's two records are alternatives, not one line", async () => {
    const thing: ModelMeta = { ...party, name: "product" };
    const bom: ModelMeta = { ...party, name: "manufacturing_bom" };
    const order: ModelMeta = {
      ...model,
      name: "manufacturing_order",
      fields: [
        field("reference"),
        field("product_id", { kind: "ref", to: "product" }),
        field("bom_id", { kind: "ref", to: "manufacturing_bom" }),
        field("quantity", { kind: "number" }),
      ],
      ui: {
        title: "{reference}",
        list: ["reference", "product_id", "bom_id", "quantity"],
        subtitle: "{product_id} × {quantity} | {bom_id} × {quantity}",
      },
    };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        const rows = url.includes("bom")
          ? [{ id: "b", name: "Frame" }]
          : [{ id: "p", name: "Bike" }];
        return new Response(JSON.stringify({ value: { rows, total: 1 } }));
      }),
    );
    await mount(
      { rows: [{ id: "o1", reference: "MO-1", product_id: "p", bom_id: "b", quantity: 5 }] },
      order,
      [{ id: "manufacturing", name: "Manufacturing", models: [order, thing, bom] }],
    );
    // The quantity stands in the amount's place, so the line names the two records only.
    await vi.waitFor(() => expect(cards()).toEqual(["Bike · Frame"]));
  });
});

/** A list `px` wide: jsdom measures nothing, so the box of the table says it. */
function listWidth(px: number) {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    get: () => px,
  });
}

describe("columns there is no room for", () => {
  afterEach(() => {
    delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
  });
  const lead: ModelMeta = {
    ...model,
    name: "lead",
    fields: [
      field("title", { required: true }),
      field("customer_id", { kind: "ref", to: "party" }),
      field("contact_name"),
      field("revenue_minor", { kind: "money" }),
      field("closes_on", { kind: "date", ui: { warn_before_days: 7 } }),
      field("stage", { kind: "select", governed: true, options: ["new", "won"] }),
    ],
    ui: {
      title: "{title}",
      list: ["title", "customer_id", "contact_name", "revenue_minor", "closes_on", "stage"],
    },
  };
  const leads: Row[] = [
    {
      id: "l1",
      title: "Twenty bikes",
      customer_id: "p1",
      contact_name: "Ann Carter",
      revenue_minor: 500,
      closes_on: "2099-01-15",
      stage: "new",
    },
  ];
  const mods: ModuleMeta[] = [{ id: "crm", name: "CRM", models: [lead] }, modules[1]!];
  const columns = () =>
    [...container.querySelectorAll("button")].find((b) =>
      b.textContent!.trim().startsWith("Columns"),
    )!;
  const counted = () => columns().textContent!.trim();

  it("are counted on the Columns button, marked in its menu, and shown when ticked (U207)", async () => {
    listWidth(1008);
    await mount({ rows: leads, total: 1 }, lead, mods);
    expect(counted()).toBe("Columns+1");
    expect(columns().getAttribute("aria-label")).toBe("Choose columns. No room for: Contact name");
    expect(columns().querySelector("[title]")!.getAttribute("title")).toBe(
      "No room for: Contact name",
    );
    await click(columns());
    const item = [...container.querySelectorAll<HTMLLabelElement>(".colmenu label")].find((l) =>
      l.textContent!.startsWith("Contact name"),
    )!;
    expect(item.textContent).toBe("Contact nameno room");
    const box = item.querySelector("input")!;
    expect(box.checked).toBe(false);
    await act(async () => box.click());
    const heads = [...container.querySelectorAll("thead th .thlabel")].map((e) => e.textContent);
    expect(heads).toContain("Contact name");
    // A column the person chose is never one there is no room for.
    expect(counted()).toBe("Columns");
    expect(columns().getAttribute("aria-label")).toBe("Choose columns");
  });

  it("are not counted when every column fits", async () => {
    listWidth(1600);
    await mount({ rows: leads, total: 1 }, lead, mods);
    expect(counted()).toBe("Columns");
    expect(columns().getAttribute("aria-label")).toBe("Choose columns");
  });
});

describe("the second line of a row", () => {
  afterEach(() => {
    delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
  });
  const entry: ModelMeta = {
    ...model,
    name: "time_entry",
    fields: [
      field("task", { required: true }),
      field("worked_on", { kind: "date", required: true }),
      field("worker", { default: "$user" }),
      field("minutes", { kind: "number" }),
      field("description"),
      field("state", { kind: "select", governed: true, options: ["draft", "submitted"] }),
    ],
    ui: {
      title: "{task} · {worked_on}",
      subtitle: "{worker} · {description}|{worker}",
      list: ["task", "worked_on", "worker", "minutes", "description", "state"],
      card_sum: "minutes",
    },
  };
  const entries: Row[] = [
    {
      id: "e1",
      task: "Paint the hall",
      worked_on: "2099-12-14",
      worker: "ann.carter",
      minutes: 90,
      description: "First coat",
      state: "draft",
    },
  ];
  const mods: ModuleMeta[] = [{ id: "timesheets", name: "Timesheets", models: [entry] }];

  it("names the person and what the row has no room for (U230)", async () => {
    listWidth(560);
    await mount({ rows: entries, total: 1 }, entry, mods);
    const cell = container.querySelector("tbody td.titlecol")!;
    expect(cell.querySelector(".rowtitle")!.textContent).toContain("Paint the hall · ");
    const under = cell.querySelector(".rowsub")!;
    expect(under.textContent).toBe("ann.carter · First coat");
    // Outside the link, so the link keeps the record's name.
    expect(under.closest("a.rowlink")).toBeNull();
  });

  it("adds none where every column fits", async () => {
    listWidth(1600);
    await mount({ rows: entries, total: 1 }, entry, mods);
    expect(container.querySelector(".rowsub")).toBeNull();
  });

  it("says the name under the number where its column would push the status off", async () => {
    const order: ModelMeta = {
      ...model,
      name: "order",
      ui: { title: "{number}" },
      fields: [
        field("number", { sequence: true }),
        field("customer_id", { kind: "ref", to: "party" }),
        field("total_minor", { kind: "money" }),
        field("state", { kind: "select", options: ["quotation", "confirmed"] }),
      ],
    };
    const orderRows: Row[] = [
      { id: "o1", number: "SO-1", customer_id: "p1", total_minor: 10, state: "quotation" },
    ];
    listWidth(544);
    await mount({ rows: orderRows, total: 1 }, order, [
      { id: "sales", name: "Sales", models: [order] },
      modules[1]!,
    ]);
    const heads = [...container.querySelectorAll("thead th")];
    expect(heads.map((th) => th.textContent!.replace(/[▲▼]/g, ""))).toEqual([
      "",
      "Number",
      "Total",
      "State",
    ]);
    const cell = container.querySelector("tbody td.titlecol")!;
    expect(cell.querySelector(".rowtitle")!.textContent).toBe("SO-1");
    expect(cell.querySelector(".rowsub")!.textContent).toBe("Baumann Bau");
  });
});

describe("a draft without its number", () => {
  const invoice: ModelMeta = {
    ...model,
    name: "invoice",
    fields: [
      field("number", { sequence: true }),
      field("customer_id", { kind: "ref", to: "party" }),
    ],
    ui: { title: "{number} | Draft · {customer_id}", list: ["number", "customer_id"] },
  };

  it("does not say in its first column what the customer's column says", async () => {
    await mount({ rows: [{ id: "i1", customer_id: "p1" }] }, invoice, [
      { id: "deals", name: "Deals", models: [invoice] },
      modules[1]!,
    ]);
    const cell = container.querySelector("tbody tr td[data-f='number'] .rowtitle")!;
    expect(cell.textContent).toBe("Invoice");
    expect(cell.className).toContain("dim");
  });
});
