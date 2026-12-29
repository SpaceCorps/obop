// @vitest-environment jsdom
// The Import dialog mounted for real (D70 and its amendment for names in a reference column): a
// real DataProvider and Dialog, a fake `fetch` that answers like the server, and jsdom for the DOM.
// A file is chosen the way a person chooses it, and the tests read what was sent and what the page
// says. The pure lookup is tested in importNames.test.ts.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "./api.ts";
import { DataProvider } from "./data.tsx";
import { ImportDialog } from "./ImportDialog.tsx";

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
const model = (name: string, fields: FieldMeta[]): ModelMeta =>
  ({
    name,
    description: "",
    can_create: true,
    can_bulk_create: true,
    can_update: true,
    can_delete: true,
    fields,
    actions: [],
  }) as unknown as ModelMeta;
const lead = model("lead", [
  field("title", { required: true }),
  field("party_id", { kind: "ref", to: "party" }),
]);
const note = model("note", [field("title", { required: true })]);
const party = model("party", [field("name", { required: true })]);
const modules = (): ModuleMeta[] =>
  [{ id: "crm", name: "CRM", models: [lead, note, party] }] as unknown as ModuleMeta[];

const ACME = "0190f0a0-0000-7000-8000-000000000001";
const parties: Row[] = [
  { id: ACME, name: "Acme Example" },
  { id: "0190f0a0-0000-7000-8000-000000000002", name: "Twin" },
  { id: "0190f0a0-0000-7000-8000-000000000003", name: "Twin" },
];

type Sent = { url: string; body: Record<string, unknown> };
let sent: Sent[];
/** How the fake server answers a search of the parties; a test may hold it or change it. */
let partySearch: () => Promise<Response>;
/** What the fake server answers to a bulk_create: the errors of the rows, by row. */
let rowErrors: { row: number; line: number; error: string }[];
let container: HTMLDivElement;
let root: Root;

const json = (value: unknown) =>
  new Response(JSON.stringify({ value }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });

function fakeServer() {
  sent = [];
  rowErrors = [];
  partySearch = async () => json({ rows: parties, total: 3 });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      sent.push({ url: String(url), body });
      if (String(url).includes("/api/party/search")) return partySearch();
      if (String(url).includes("/bulk_create")) {
        const total = String(body.csv).split(/\r?\n/).filter(Boolean).length - 1;
        const failed = rowErrors.length;
        return json({
          ok: failed === 0,
          total,
          valid: total - failed,
          ...(body.dry_run ? {} : { created: total - failed }),
          failed,
          errors: rowErrors,
        });
      }
      return json({ rows: [], total: 0 });
    }),
  );
}

const settle = () =>
  act(async () => {
    await new Promise((done) => setTimeout(done, 0));
  });
const text = () => document.body.textContent ?? "";
const bulk = () => sent.filter((s) => s.url.includes("/bulk_create"));
const searches = (m: string) => sent.filter((s) => s.url.includes(`/api/${m}/search`));

async function mount(m: ModelMeta = lead, title = "Leads") {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules()}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ImportDialog model={m} title={title} onClose={() => {}} />
      </DataProvider>,
    );
  });
}

const fileInput = () => document.body.querySelector<HTMLInputElement>('input[type="file"]')!;

/** Choose a file as a person does: the browser hands it to the input and says it changed. */
async function put(body: BlobPart, name = "leads.csv") {
  const input = fileInput();
  const file = new File([body], name, { type: "text/csv" });
  Object.defineProperty(input, "files", { value: [file], configurable: true });
  await act(async () => {
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

/** Choose a file, and wait until the dialog has checked it. */
async function choose(body: BlobPart, name = "leads.csv") {
  await put(body, name);
  for (let i = 0; i < 40 && !/Rows ready|cannot be imported/.test(text()); i++) await settle();
}

/** The Import button, once a check offers it. */
const importButton = () =>
  [...document.body.querySelectorAll("button")].find((b) =>
    /^Import 1 rows?$/.test((b.textContent ?? "").trim()),
  );

const problemCells = () =>
  [...document.body.querySelectorAll<HTMLElement>("td.cell-main")].map((td) => td.innerHTML);

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  fakeServer();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the Import dialog with names in a reference column", () => {
  it("says what a reference column takes, only when the model has one", async () => {
    await mount();
    expect(text()).toContain(
      "A column that points to another record (Party) takes the name of that record",
    );
    expect(text()).not.toContain("References are the id of the record");
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount(note);
    expect(text()).not.toContain("A column that points to another record");
  });

  it("looks a name up once, and the check and the import send the same text", async () => {
    await mount();
    await choose("title,party_id\r\nA, acme EXAMPLE \r\n");
    expect(searches("party")).toHaveLength(1);
    expect(bulk()).toHaveLength(1);
    expect(bulk()[0]!.body.csv).toBe(`title,party_id\r\nA,${ACME}\r\n`);
    expect(bulk()[0]!.body.dry_run).toBe(true);
    // Another mode checks again with the same text, and no new lookup.
    const select = document.body.querySelector<HTMLSelectElement>("select")!;
    await act(async () => {
      select.value = "partial";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    for (let i = 0; i < 10 && bulk().length < 2; i++) await settle();
    await settle();
    const go = [...document.body.querySelectorAll("button")].find((b) =>
      /^Import 1 rows?$/.test((b.textContent ?? "").trim()),
    )!;
    await act(async () => go.click());
    for (let i = 0; i < 20 && bulk().length < 3; i++) await settle();
    expect(bulk().map((b) => b.body.csv)).toEqual([
      `title,party_id\r\nA,${ACME}\r\n`,
      `title,party_id\r\nA,${ACME}\r\n`,
      `title,party_id\r\nA,${ACME}\r\n`,
    ]);
    expect(bulk()[2]!.body.dry_run).toBeUndefined();
    expect(typeof bulk()[2]!.body.idempotency_key).toBe("string");
    expect(searches("party")).toHaveLength(1);
  });

  it("takes off the apostrophe an export put before a formula, also before a name lookup", async () => {
    await mount();
    await choose(`title,party_id\r\n'=1+1,' Acme Example\r\n'+49,${ACME}\r\n`);
    // The apostrophe goes from the text; a name the person wrote is looked up as usual.
    expect(bulk()[0]!.body.csv).toBe(`title,party_id\r\n=1+1,' Acme Example\r\n+49,${ACME}\r\n`);
  });

  it("sends a file of ids byte for byte and looks nothing up", async () => {
    await mount();
    const file = `\ufefftitle;party_id\r\n"A; b";${ACME}\r\nB;\r\n`;
    await choose(file);
    // The dialog decodes the file's bytes with a strict UTF-8 `TextDecoder`, which drops a leading
    // byte order mark (the Encoding standard); every other character is sent as written.
    expect(bulk()[0]!.body.csv).toBe(file.slice(1));
    expect(searches("party")).toHaveLength(0);
  });

  it("shows its own sentence for a name it could not match, and the server's when it is about something else", async () => {
    await mount();
    rowErrors = [
      {
        row: 1,
        line: 2,
        error: "lead.party_id must be the id of a party; there is no party Nobody Example",
      },
      { row: 2, line: 3, error: "lead.title is required" },
    ];
    await choose("title,party_id\nA,Nobody Example\n,Twin\n");
    expect(bulk()[0]!.body.csv).toBe("title,party_id\nA,Nobody Example\n,Twin\n");
    const cells = problemCells();
    // The same thing: the server's words about the missing party are not repeated.
    expect(cells[0]).toBe(
      "No party is named “Nobody Example” (column party_id). Check the spelling, or add it first.",
    );
    // Something else: our sentence, then the server's on a second line.
    expect(cells[1]).toContain(
      "More than one party is named “Twin” (column party_id). Give one of them another name, or write the id of the one you mean: open it and copy the text after “id=” from the address bar.",
    );
    expect(cells[1]).toMatch(/address bar\.<br>.*required/);
  });

  it("brings the report into view and moves the focus to it", async () => {
    const scrolled: Element[] = [];
    const scroll = vi.fn(function (this: Element) {
      scrolled.push(this);
    });
    Object.defineProperty(Element.prototype, "scrollIntoView", {
      configurable: true,
      value: scroll,
    });
    try {
      await mount();
      await choose(`title,party_id\nA,${ACME}\n`);
      const result = document.body.querySelector(".import-result")!;
      expect(result.textContent).toContain("Rows ready: 1. Rows with problems: 0.");
      expect(scrolled).toContain(result);
      expect(scroll).toHaveBeenCalledWith({ block: "nearest" });
      expect(document.activeElement).toBe(result);
    } finally {
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  it("a file chosen while the names of another are looked up wins, and the input waits", async () => {
    let release!: () => void;
    const held = new Promise<void>((done) => (release = done));
    partySearch = async () => {
      await held;
      return json({ rows: parties, total: 3 });
    };
    await mount();
    await put("title,party_id\nOld row,Acme Example\n", "first.csv");
    for (let i = 0; i < 10 && searches("party").length === 0; i++) await settle();
    expect(text()).toContain("Looking up the names in your file...");
    // No second file while the names are looked up: the input is disabled with its button.
    expect(fileInput().disabled).toBe(true);
    // A change the browser delivers all the same: the newer file is checked, the older one stops.
    const second = `title,party_id\nNew row,${ACME}\n`;
    await put(second, "second.csv");
    for (let i = 0; i < 20 && !/Rows ready/.test(text()); i++) await settle();
    await act(async () => release());
    for (let i = 0; i < 10; i++) await settle();
    expect(text()).toContain("second.csv");
    expect(bulk().map((b) => b.body.csv)).toEqual([second]);
    await act(async () => importButton()!.click());
    for (let i = 0; i < 20 && bulk().length < 2; i++) await settle();
    expect(bulk()[1]!.body.dry_run).toBeUndefined();
    expect(bulk()[1]!.body.csv).toBe(second);
  });

  it("empties the file input after a pick, so choosing the same file again reads it again", async () => {
    await mount();
    const set = vi.fn();
    Object.defineProperty(fileInput(), "value", { configurable: true, get: () => "", set });
    await choose(`title,party_id\nA,${ACME}\n`);
    expect(set).toHaveBeenCalledWith("");
    expect(bulk()).toHaveLength(1);
  });

  it("does not match a name when the list holds records back, and says it cannot be sure", async () => {
    // More parties than one load gives (the server counts 6,000 and sends one): a name found
    // among the loaded rows may be another record's too.
    partySearch = async () => json({ rows: [parties[0]!], total: 6000 });
    rowErrors = [
      {
        row: 1,
        line: 2,
        error: "lead.party_id must be the id of a party; there is no party Acme Example",
      },
    ];
    await mount();
    await choose("title,party_id\nA,Acme Example\n");
    expect(bulk()[0]!.body.csv).toBe("title,party_id\nA,Acme Example\n");
    expect(problemCells()).toEqual([
      "The import cannot be sure which party “Acme Example” means (column party_id). Write its id instead: open the record and copy the text after “id=” from the address bar.",
    ]);
  });

  it("leaves a column as written when its records cannot be loaded", async () => {
    partySearch = async () =>
      new Response(JSON.stringify({ error: "forbidden" }), {
        status: 403,
        headers: { "content-type": "application/json" },
      });
    rowErrors = [
      {
        row: 1,
        line: 2,
        error: "lead.party_id must be the id of a party; there is no party Acme Example",
      },
    ];
    await mount();
    await choose("title,party_id\nA,Acme Example\n");
    expect(searches("party")).toHaveLength(1);
    expect(bulk()[0]!.body.csv).toBe("title,party_id\nA,Acme Example\n");
    // No sentence of the dialog's: it did not see the records, so the server's words stand.
    expect(problemCells()).toEqual([
      "lead.party_id must be the id of a party; there is no party Acme Example",
    ]);
  });

  it("leaves a column as written when the person may not read the model it points to", async () => {
    // `account` is not among the person's models: no lookup, and the check runs as before.
    const deal = model("deal", [
      field("title", { required: true }),
      field("account_id", { kind: "ref", to: "account" }),
    ]);
    await mount(deal);
    await choose("title,account_id\nA,Main Account\n");
    expect(sent.filter((s) => s.url.includes("/api/account/"))).toHaveLength(0);
    expect(bulk().map((b) => b.body.csv)).toEqual(["title,account_id\nA,Main Account\n"]);
    expect(text()).toContain("Rows ready");
  });

  it("refuses a file that the ids make larger than 1 MiB, and sends nothing", async () => {
    // 1000 rows of a long title and a name of 12 characters: 1,035,015 bytes as chosen, and
    // 24,000 more once each name is its id of 36 characters.
    const body = `title,party_id\n${`${"t".repeat(1021)},Acme Example\n`.repeat(1000)}`;
    expect(new TextEncoder().encode(body).length).toBe(1_035_015);
    await mount();
    await choose(body);
    expect(searches("party")).toHaveLength(1);
    expect(text()).toContain(
      "With the names looked up, the file is larger than 1 MiB. Split it into smaller files.",
    );
    expect(bulk()).toHaveLength(0);
  });

  it("refuses a file that would be over 1 MiB only once read, because it is not UTF-8", async () => {
    // Files of about 400 KB, most of their bytes not UTF-8: each becomes U+FFFD (three bytes) when
    // read, so the text would be over 1 MiB though no name made it so. The bytes are refused first.
    const enc = new TextEncoder();
    const bad = (n: number) => [...new Uint8Array(n).fill(0xff)];
    // One cell of 400,000 such bytes (over the cell limit once read)...
    const oneCell = new Uint8Array([
      ...enc.encode("title,party_id\nA,Nobody\nB,"),
      ...bad(400_000),
      10,
    ]);
    // ...and 999 cells of 400 (each under it; only the whole text is over).
    const row = [...enc.encode("B,"), ...bad(400), 10];
    const manyCells = new Uint8Array([
      ...enc.encode("title,party_id\nA,Nobody\n"),
      ...Array.from({ length: 999 }, () => row).flat(),
    ]);
    expect([oneCell.length, manyCells.length]).toEqual([400_027, 402_621]);
    await mount();
    for (const file of [oneCell, manyCells]) {
      await choose(file);
      expect(text()).toContain("The file is not saved as UTF-8");
      expect(text()).not.toContain("With the names looked up");
    }
    expect(bulk()).toHaveLength(0);
    expect(searches("party")).toHaveLength(0);
  });
});

describe("a file that is not UTF-8", () => {
  // Made of bytes: a string given to `File` is always written as UTF-8.
  const bytes = (...parts: (string | number[])[]) =>
    new Uint8Array(parts.flatMap((p) => (typeof p === "string" ? [...enc.encode(p)] : p)));
  const enc = new TextEncoder();
  const refusal =
    "The file is not saved as UTF-8, so letters like ü or é would be damaged. In Excel, save it as “CSV UTF-8” and choose it again.";
  /** "Kühl Café" as Excel's plain "CSV" writes it (Windows-1252: ü is FC, é is E9). */
  const windows1252 = bytes("title\r\nK", [0xfc], "hl Caf", [0xe9], "\r\n");
  const utf8 = bytes("title\r\nK", [0xc3, 0xbc], "hl Caf", [0xc3, 0xa9], "\r\n");
  const importNow = () =>
    [...document.body.querySelectorAll("button")].find((b) =>
      (b.textContent ?? "").startsWith("Import"),
    )!;

  it("is refused before anything is looked up or sent", async () => {
    await mount();
    sent = [];
    // With a name to look up, which must not happen either.
    await choose(bytes("title,party_id\r\nK", [0xfc], "hl,Acme Example\r\n"));
    expect(text()).toContain("The file cannot be imported");
    expect(text()).toContain(refusal);
    expect(importNow().disabled).toBe(true);
    // Nor does the choice for wrong rows check the refused file.
    const select = document.body.querySelector<HTMLSelectElement>("select")!;
    await act(async () => {
      select.value = "partial";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
    expect(text()).toContain(refusal);
    expect(sent).toEqual([]);
  });

  it("is refused when it is UTF-16 with a byte order mark", async () => {
    await mount();
    const units = [..."title\r\nKühl\r\n"].map((c) => c.charCodeAt(0));
    const little = [0xff, 0xfe, ...units.flatMap((u) => [u & 0xff, u >> 8])];
    const big = [0xfe, 0xff, ...units.flatMap((u) => [u >> 8, u & 0xff])];
    for (const file of [little, big]) {
      await choose(bytes(file));
      expect(text()).toContain(refusal);
    }
    expect(bulk()).toHaveLength(0);
  });

  it("does not stop UTF-8 with ü and é, with or without a byte order mark", async () => {
    await mount();
    await choose(utf8);
    expect(text()).toContain("Rows ready: 1. Rows with problems: 0.");
    await choose(bytes([0xef, 0xbb, 0xbf], [...utf8]));
    expect(text()).toContain("Rows ready: 1. Rows with problems: 0.");
    expect(bulk().map((b) => b.body.csv)).toEqual([
      "title\r\nKühl Café\r\n",
      "title\r\nKühl Café\r\n",
    ]);
  });

  it("does not stop UTF-8 that holds the character U+FFFD itself", async () => {
    await mount();
    await choose(bytes("title\nWhat ", [0xef, 0xbf, 0xbd], " means\n"));
    expect(text()).toContain("Rows ready: 1. Rows with problems: 0.");
    expect(bulk().map((b) => b.body.csv)).toEqual(["title\nWhat \ufffd means\n"]);
  });

  it("can be saved again under the same name and chosen again, and the other way round", async () => {
    await mount();
    await choose(windows1252);
    expect(text()).toContain(refusal);
    await put(utf8);
    for (let i = 0; i < 20 && !/Rows ready/.test(text()); i++) await settle();
    expect(text()).not.toContain(refusal);
    expect(importButton()!.disabled).toBe(false);
    expect(bulk()).toHaveLength(1);
    // A refused file after a good one: nothing of the good one is left to import.
    await put(windows1252);
    for (let i = 0; i < 20 && !/cannot be imported/.test(text()); i++) await settle();
    expect(text()).toContain(refusal);
    expect(text()).not.toContain("Rows ready");
    expect(importNow().disabled).toBe(true);
    expect(bulk()).toHaveLength(1);
  });

  it("says nothing when a newer file was chosen while it was still read", async () => {
    await mount();
    let release!: (b: ArrayBuffer) => void;
    const slow = new File([windows1252], "slow.csv", { type: "text/csv" });
    // Held whichever way the dialog reads it.
    const held = new Promise<ArrayBuffer>((done) => (release = done));
    slow.arrayBuffer = () => held;
    slow.text = async () => new TextDecoder().decode(await held);
    Object.defineProperty(fileInput(), "files", { value: [slow], configurable: true });
    await act(async () => {
      fileInput().dispatchEvent(new Event("change", { bubbles: true }));
    });
    await choose(utf8, "newer.csv");
    await act(async () => release(windows1252.buffer));
    for (let i = 0; i < 10; i++) await settle();
    expect(text()).toContain("newer.csv");
    expect(text()).toContain("Rows ready: 1. Rows with problems: 0.");
    expect(text()).not.toContain("cannot be imported");
    expect(bulk()).toHaveLength(1);
  });
});

describe("what the dialog says and offers (U108, U123)", () => {
  const item = model("item", [
    field("party_id", { kind: "ref", to: "party", required: true }),
    field("quantity", { kind: "number", readonly: true }),
    field("state", { kind: "select", options: ["draft", "done"], governed: true }),
    field("reorder_level", { kind: "number" }),
  ]);
  /** The text of the template the dialog offers. */
  async function template(): Promise<string> {
    let made: Blob | undefined;
    URL.createObjectURL = vi.fn((b: Blob) => ((made = b), "blob:x")) as typeof URL.createObjectURL;
    URL.revokeObjectURL = vi.fn();
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const button = [...document.body.querySelectorAll("button")].find((b) =>
      /Download a template/.test(b.textContent ?? ""),
    )!;
    await act(async () => button.click());
    return new Promise((done) => {
      const reader = new FileReader();
      reader.onload = () => done(String(reader.result));
      reader.readAsText(made!);
    });
  }

  it("names the columns by their titles, and offers none the system sets", async () => {
    await mount(item);
    expect(text()).toContain("The first line holds the column names.");
    expect(text()).toContain("Required: Party");
    const all = document.body.querySelector("details")!;
    expect(all.querySelector("summary")!.textContent).toBe("All columns");
    expect(all.textContent).toContain("Reorder level");
    expect(text()).not.toMatch(/party_id|reorder_level|UTF-8|1 MiB|Quantity|State/);
    expect(await template()).toBe("Party,Reorder level\r\n");
  });

  it("says how Stock gets its quantity", async () => {
    await mount(model("inventory_item", [field("lot"), field("quantity", { readonly: true })]));
    // The names are those of the columns a file of stock moves has.
    expect(text()).toContain("On hand comes from stock moves");
    expect(text()).toContain("(Kind Receipt, To location)");
  });

  it("says a file with its first line alone has no rows, and offers no import", async () => {
    await mount(item);
    await choose("Party,Reorder level\r\n");
    expect(text()).toContain("The file has its first line but no rows under it.");
    expect(text()).not.toContain("Ready");
    const go = [...document.body.querySelectorAll("button")].find((b) =>
      (b.textContent ?? "").startsWith("Import"),
    )!;
    expect(go.disabled).toBe(true);
  });

  it("counts one row as one row", async () => {
    await mount();
    await choose("title\r\nA\r\n");
    expect(text()).toContain("Import 1 row");
    expect(text()).not.toContain("Import 1 rows");
  });
});

describe("a file as the list exports it (U107, U171)", () => {
  const contact = model("contact", [
    field("name", { required: true }),
    field("email"),
    field("list_id", { kind: "ref", to: "party" }),
  ]);
  const column = () =>
    [...document.body.querySelectorAll<HTMLSelectElement>(".import-dialog select")].find((s) =>
      [...s.options].some((o) => o.textContent === "Leave this column out"),
    );

  it("is read by its titles, and asks what an unknown column fills", async () => {
    await mount(contact);
    await choose("Name,E-Mail,List\r\nAnna,anna@example.com,Acme Example\r\n");
    expect(bulk()[0]!.body.csv).toBe(`name,list_id\r\nAnna,${ACME}\r\n`);
    const select = column()!;
    expect(select.parentElement!.parentElement!.textContent).toContain("E-Mail");
    await act(async () => {
      select.value = "email";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    for (let i = 0; i < 40 && bulk().length < 2; i++) await settle();
    expect(bulk()[1]!.body.csv).toBe(`name,email,list_id\r\nAnna,anna@example.com,${ACME}\r\n`);
    expect(column()!.value).toBe("email");
  });

  it("says in the person's words which line and column a problem is in", async () => {
    await mount(contact);
    rowErrors = [{ row: 1, line: 2, error: "contact.list_id: there is no party Nobody" }];
    await choose('Extra,Name,List\r\n"two\nlines",Anna,Nobody\r\n');
    expect(bulk()[0]!.body.csv).toBe("name,list_id\r\nAnna,Nobody\r\n");
    expect(problemCells()[0]).toContain("(column List)");
    expect(document.body.querySelector('td[data-label="Line"]')!.textContent).toBe("2");
  });
});

describe("amounts in a file", () => {
  beforeEach(async () => {
    await setInstanceDefaults({ currency: "EUR" });
  });

  const product = model("product", [
    field("name", { required: true }),
    field("list_price_minor", { kind: "money" }),
  ]);

  it("asks for amounts as people write them, not in the smallest unit (U108)", async () => {
    await mount(product);
    expect(text()).not.toContain("smallest unit");
    await choose('Name,List price\nDrill,"24,90"\n', "prices.csv");
    expect(bulk()[0]!.body.csv).toBe("name,list_price_minor\nDrill,2490\n");
  });

  it("reads an amount in the currency its Currency column names", async () => {
    await mount(product);
    await choose("Name,List price,Currency\nDrill,2500,JPY\n", "prices.csv");
    expect(bulk()[0]!.body.csv).toBe("name,list_price_minor\nDrill,2500\n");
    expect(text()).toContain("List price: ¥2,500");
  });

  it("shows what each money column comes to after the check", async () => {
    await mount(product);
    await choose("name,list_price_minor\nDrill,25\nLathe,129900\n", "prices.csv");
    expect(text()).toContain("List price: €0.25 to €1,299.00");
  });

  /** The server's words for a money cell it could not read (bulk.rs). */
  const notCents = (value: string) =>
    `product.list_price_minor must be a whole number of minor currency units such as cents, without a decimal point, not "${value}"`;

  it("does not ask for cents in a column it reads as amounts", async () => {
    await mount(product);
    rowErrors = [{ row: 2, line: 3, error: notCents("abc") }];
    await choose("Name,List price\nDrill,5990\nLathe,abc\n", "prices.csv");
    expect(bulk()[0]!.body.csv).toBe("name,list_price_minor\nDrill,599000\nLathe,abc\n");
    expect(problemCells()).toEqual([
      "List price must be an amount such as 1234.50, without a currency sign or a thousands separator, not “abc”",
    ]);
  });

  it("keeps the server's words for a column headed by the field's name, read in cents", async () => {
    await mount(product);
    rowErrors = [{ row: 1, line: 2, error: notCents("12.50") }];
    await choose("name,list_price_minor\nDrill,12.50\n", "prices.csv");
    expect(problemCells()).toEqual([
      "List price must be an amount in cents, without a decimal point, not “12.50”",
    ]);
  });
});

it("names the records in the plural and in sentence case in its title (U168)", async () => {
  await mount(lead, "Manufacturing order");
  expect(text()).toContain("Import manufacturing orders from a CSV file");
});
