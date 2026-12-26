// The CSV export of a list: every amount with the decimals of its own currency and that currency
// named beside it, also when it comes from another record (a bank line's journal).
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setInstanceDefaults, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "./api.ts";
import { loadCurrencySources, recordsCsv } from "./exportCsv.ts";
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
