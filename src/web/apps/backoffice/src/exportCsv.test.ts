// The CSV export of a list: every amount with the decimals of its own currency and that currency
// named beside it, also when it comes from another record (a bank line's journal).
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "./api.ts";
import { exportColumns, loadCurrencySources, recordsCsv } from "./exportCsv.ts";
import type { PresentCtx } from "./presentation.ts";

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  await setInstanceDefaults({ currency: "EUR" });
});

const f = (name: string, kind: FieldMeta["kind"], more: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  description: "",
  class: "none",
  personal_data: false,
  kind,
  required: false,
  ...more,
});
const model = (name: string, fields: FieldMeta[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
});

describe("recordsCsv", () => {
  it("names the currency of each amount after the last one, and starts with a byte order mark", () => {
    const order = model("sale_order", [
      f("number", "text"),
      f("currency", "text"),
      f("total", "money"),
      f("state", "text"),
    ]);
    const cols = [order.fields[0]!, order.fields[2]!, order.fields[3]!];
    const rows = [
      { id: "1", number: "SO-1", currency: "USD", total: 1039000, state: "sent" },
      { id: "2", number: "SO-2", currency: "JPY", total: 5000, state: "sent" },
      { id: "3", number: "SO-3", total: 1050, state: "sent" },
    ] as Row[];
    expect(recordsCsv(order, cols, rows, { instanceCurrency: "EUR" })).toBe(
      "\uFEFFNumber,Total,Currency,State\r\n" +
        "SO-1,10390.00,USD,sent\r\n" +
        "SO-2,5000,JPY,sent\r\n" +
        "SO-3,10.50,EUR,sent\r\n",
    );
  });

  it("adds no column when the record's currency field is one already", () => {
    const claim = model("claim", [f("currency", "text"), f("amount", "money")]);
    const rows = [{ id: "1", currency: "KWD", amount: 5500 }] as Row[];
    expect(recordsCsv(claim, claim.fields, rows, {})).toBe(
      "\uFEFFCurrency,Amount\r\nKWD,5.500\r\n",
    );
  });

  // D70: a spreadsheet runs a cell that starts with =, +, -, @, a tab or a carriage return.
  it("writes a text a spreadsheet would run with an apostrophe before it", () => {
    const lead = model("lead", [
      f("title", "text"),
      f("note", "longtext"),
      f("party_id", "ref", { to: "party" }),
      f("stage", "select", { options: ["-new"] }),
      f("balance", "money"),
      f("level", "number"),
      f("rate", "decimal", { scale: 2 }),
      f("due_on", "date"),
      f("at", "datetime"),
      f("plain", "text"),
    ]);
    const rows = [
      {
        id: "1",
        title: '=HYPERLINK("http://example.invalid","open")',
        note: "+49 30 123456 called back",
        party_id: "p1",
        stage: "-new",
        balance: -1250,
        level: -3,
        rate: "-0.50",
        due_on: "-2026-01-01",
        at: "-0001-01-01T00:00:00.000000Z",
        plain: "a = b, not at the start",
      },
      { id: "2", title: "\tindented", note: "\rreturn", plain: "@here" },
    ] as Row[];
    const csv = recordsCsv(lead, lead.fields, rows, {
      refText: () => "@Bob Ltd",
      instanceCurrency: "EUR",
    });
    expect(csv).toBe(
      "\uFEFFTitle,Note,Party,Stage,Balance,Currency,Level,Rate,Due on,At,Plain\r\n" +
        `"'=HYPERLINK(""http://example.invalid"",""open"")",'+49 30 123456 called back,'@Bob Ltd,` +
        '\'-new,-12.50,EUR,-3,-0.50,-2026-01-01,-0001-01-01T00:00:00.000000Z,"a = b, not at the start"\r\n' +
        `'\tindented,"'\rreturn",,,,EUR,,,,,'@here\r\n`,
    );
  });

  it("guards a head too", () => {
    const m = model("thing", [f("sum", "money", { labels: { en: "=Sum" } })]);
    expect(recordsCsv(m, m.fields, [], { instanceCurrency: "EUR" })).toBe(
      "\uFEFF'=Sum,Currency\r\n",
    );
  });

  it("writes a time of day as the clock shows it, not as minutes after midnight", () => {
    const slot = model("slot", [f("start_minute", "number"), f("people", "number")]);
    const rows = [
      { id: "1", start_minute: 570, people: 570 },
      { id: "2", start_minute: 0, people: 2 },
      // Not a time of one day: written as stored, so nothing is lost.
      { id: "3", start_minute: 1440 },
    ] as Row[];
    expect(recordsCsv(slot, slot.fields, rows, {})).toBe(
      "\uFEFFStart time,People\r\n09:30,570\r\n00:00,2\r\n1440,\r\n",
    );
  });

  it("takes the columns the person chose, else every column of the list", () => {
    const m = model("thing", [f("name", "text"), f("note", "text"), f("state", "text")]);
    expect(exportColumns(m, m.fields, null).map((x) => x.name)).toEqual(["name", "note", "state"]);
    expect(exportColumns(m, m.fields, ["state", "gone", "name"]).map((x) => x.name)).toEqual([
      "state",
      "name",
    ]);
    expect(exportColumns(m, m.fields, ["gone"])).toHaveLength(3);
  });

  it("loads the journal of a bank line before writing its amount", async () => {
    const journal = model("journal", [f("currency", "text")]);
    const line = model("statement_line", [
      f("journal_id", "ref", { to: "journal" }),
      f("amount", "money", { ui: { currency_from: "journal_id.currency" } }),
    ]);
    const cached: Record<string, Row[]> = {};
    const loaded: string[] = [];
    const store = {
      load: async (name: string) => {
        loaded.push(name);
        cached[name] = [{ id: "j1", currency: "JPY" } as Row];
      },
    };
    const ctx: PresentCtx = {
      refText: () => "Yen bank",
      rowOf: (m, id) => cached[m]?.find((r) => r.id === id),
      modelOf: (m) => (m === "journal" ? journal : undefined),
      instanceCurrency: "EUR",
    };
    const rows = [{ id: "1", journal_id: "j1", amount: 1400000 }] as Row[];
    const cols = line.fields;
    await loadCurrencySources(line, cols, ctx.modelOf!, store);
    expect(loaded).toEqual(["journal"]);
    expect(recordsCsv(line, cols, rows, ctx)).toBe(
      "\uFEFFJournal,Amount,Currency\r\nYen bank,1400000,JPY\r\n",
    );
    // A journal that cannot be read: its currency is left empty rather than guessed.
    const unknown = [{ id: "2", journal_id: "j9", amount: 500 }] as Row[];
    expect(recordsCsv(line, cols, unknown, ctx)).toContain("Yen bank,5.00,\r\n");
  });
});
