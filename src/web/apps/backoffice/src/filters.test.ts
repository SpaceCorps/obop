// filters.ts: the filters the control panel generates and the fields its search offers.
import { beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { Command, FieldMeta, ModelMeta } from "./api.ts";
import {
  boolFields,
  CUSTOM_OPS,
  dateFilters,
  defaultFilter,
  isOn,
  openStates,
  optionFields,
  parseWhere,
  quickFilters,
  quickLabel,
  rangeDays,
  rangeFields,
  sameCond,
  searchTargets,
  todayIn,
  toggleQuick,
  waitingStates,
  type QuickFilter,
} from "./filters.ts";
import { matchCond, type Cond, type Lookup } from "./query.ts";

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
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
const model = (name: string, fields: FieldMeta[], more: Partial<ModelMeta> = {}): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
  ...more,
});
const act = (id: string, from: string | null, to: string): Command => ({
  id: `ticket.${id}`,
  description: "",
  needs_approval: false,
  field: "state",
  from,
  to,
});

const ticket = model(
  "ticket",
  [
    f("subject", "text", { required: true }),
    f("number", "text", { sequence: true }),
    f("state", "select", {
      options: ["new", "in_progress", "resolved", "closed", "cancelled"],
      governed: true,
    }),
    f("priority", "select", { options: ["low", "high"] }),
    f("customer_id", "ref", { to: "party", required: true }),
    f("assignee", "text"),
    f("deadline", "date"),
    f("opened_on", "date", { required: true }),
    f("health_note", "longtext", { class: "special_category" }),
    f("iban", "text", { class: "financial" }),
    f("external_id", "text"),
    f("active", "bool"),
  ],
  {
    actions: [
      act("take", "new", "in_progress"),
      act("resolve", "in_progress", "resolved"),
      act("close", "resolved", "closed"),
      act("reopen", "closed", "in_progress"),
      act("cancel", null, "cancelled"),
    ],
  },
);
const ctx = { user: "ada", today: "2026-11-15", firstDay: 1 };

describe("custom filter operators", () => {
  it("offers nothing on a json value or a list of texts, and only emptiness on a numeric", () => {
    expect(CUSTOM_OPS.json).toBe("none");
    expect(CUSTOM_OPS.text_list).toBe("none");
    expect(CUSTOM_OPS.numeric).toBe("set");
    expect(CUSTOM_OPS.decimal).toBe("range");
    expect(CUSTOM_OPS.longtext).toBe("text");
  });
});

describe("search targets", () => {
  it("offers at most five: title, number, refs, selects; never private or id-like fields", () => {
    const names = searchTargets(ticket, ticket.fields).map((x) => x.name);
    expect(names).toEqual(["subject", "number", "customer_id", "state", "priority"]);
    expect(names).not.toContain("iban");
    expect(names).not.toContain("health_note");
    expect(names).not.toContain("external_id");
  });
  it("only fields the person sees", () => {
    const seen = ticket.fields.filter((x) => x.name !== "customer_id");
    expect(searchTargets(ticket, seen).map((x) => x.name)).not.toContain("customer_id");
  });
});

describe("open states", () => {
  it("are the states with a move forward, never a bad end", () => {
    expect(openStates(ticket)).toEqual({
      field: ticket.fields.find((x) => x.name === "state"),
      states: ["new", "in_progress", "resolved"],
    });
  });
  it("need actions on the status", () => {
    expect(openStates(model("x", ticket.fields))).toBeNull();
  });
});

describe("quick filters", () => {
  const quick = quickFilters(ticket, ticket.fields, ctx);
  const byKey = (k: string) => quick.find((q) => q.key === k)!;
  it("generates Open, Overdue, Mine and Archived", () => {
    expect(quick.map((q) => q.label)).toEqual(["Open", "Overdue", "Mine", "Archived"]);
    expect(byKey("open").conds).toEqual([
      { op: "is", f: "state", v: ["new", "in_progress", "resolved"] },
    ]);
    // A resolved ticket's deadline no longer counts, as its date in the list says.
    expect(byKey("overdue").conds).toEqual([
      { op: "range", f: "deadline", max: "2026-11-14" },
      { op: "is", f: "state", v: ["new", "in_progress"] },
    ]);
    expect(byKey("mine").conds).toEqual([{ op: "is", f: "assignee", v: ["ada"] }]);
    expect(byKey("archived").conds).toEqual([{ op: "bool", f: "active", v: false }]);
  });
  it("names Open, Overdue and Mine with the words for records, not the verb on a button", async () => {
    // "Open" is also the message of the button that opens something ("Öffnen" in German).
    provideCatalogue("de", {
      Open: "Öffnen",
      "filter\u0004Open": "Offen",
      "filter\u0004Overdue": "Überfällig",
      "filter\u0004Mine": "Meine",
    });
    await setLanguage("de");
    expect(quickFilters(ticket, ticket.fields, ctx).map((q) => q.label)).toEqual([
      "Offen",
      "Überfällig",
      "Meine",
      "Archived",
    ]);
  });
  it("Mine follows the owner the server knows, and needs a user", () => {
    const own = model("doc", [f("owner", "text"), f("assignee", "text")], {
      access: { own: "owner" },
    });
    expect(quickFilters(own, own.fields, ctx).find((q) => q.kind === "mine")?.conds).toEqual([
      { op: "is", f: "owner", v: ["ada"] },
    ]);
    expect(quickFilters(own, own.fields, { today: ctx.today }).some((q) => q.kind === "mine")).toBe(
      false,
    );
  });
  it("an expiry date says Expired", () => {
    const lic = model("licence", [f("expires_on", "date")]);
    expect(quickFilters(lic, lic.fields, ctx).map((q) => q.label)).toEqual(["Expired"]);
  });
  it("saved filters from the package come first, and one the browser cannot read is left out", () => {
    const m = {
      ...ticket,
      ui: {
        filter: [
          {
            label: "My open",
            where: 'assignee == $user && (state == "new" || state == "resolved")',
          },
          { label: "Odd", where: "sum(lines.qty) > 3" },
        ],
      },
    };
    const q = quickFilters(m, m.fields, ctx);
    expect(q[0]).toMatchObject({
      label: "My open",
      conds: [
        { op: "is", f: "assignee", v: ["ada"] },
        { op: "is", f: "state", v: ["new", "resolved"] },
      ],
    });
    expect(q.some((x) => x.label === "Odd")).toBe(false);
  });
  it("a saved filter that needs a date to be set is kept (accounting's Open items)", () => {
    const m = {
      ...ticket,
      ui: { filter: [{ label: "Open", where: 'deadline != null && state != "closed"' }] },
    };
    expect(quickFilters(m, m.fields, ctx)[0]).toMatchObject({
      label: "Open",
      conds: [
        { op: "isnot", f: "deadline", v: [""] },
        { op: "isnot", f: "state", v: ["closed"] },
      ],
    });
  });
  it("a saved filter shows the label the package translated it with (U10)", async () => {
    const m = {
      ...ticket,
      ui: {
        filter: [
          { label: "Not done", where: 'state != "closed"', labels: { de: "Nicht erledigt" } },
        ],
      },
    };
    expect(quickFilters(m, m.fields, ctx)[0]!.label).toBe("Not done");
    provideCatalogue("de", {});
    await setLanguage("de");
    expect(quickFilters(m, m.fields, ctx)[0]!.label).toBe("Nicht erledigt");
  });
  describe("a generated filter is left out beside a saved one that keeps the same (U167)", () => {
    const beside = (label: string, where: string, more: Partial<ModelMeta> = {}) => {
      const m = { ...ticket, ui: { filter: [{ label, where }] }, ...more };
      return quickFilters(m, m.fields, ctx).map((q) => q.label);
    };

    it("however the conditions are written", () => {
      // Open: new, in_progress and resolved.
      expect(beside("Not done", "state != closed && state != cancelled")).toEqual([
        "Not done",
        "Overdue",
        "Mine",
        "Archived",
      ]);
      // Overdue: a passed deadline on a new ticket or one in progress.
      expect(
        beside(
          "Late",
          "deadline < today && state != resolved && state != closed && state != cancelled",
        ),
      ).toEqual(["Late", "Open", "Mine", "Archived"]);
    });

    it("Open beside a saved 'not ...' filter that lets every open state through (U076)", () => {
      expect(beside("Not closed", "state != closed")).toEqual([
        "Not closed",
        "Overdue",
        "Mine",
        "Archived",
      ]);
      // Narrower than Open, or not only about the status: Open stays.
      expect(beside("Not resolved", "state != resolved")).toContain("Open");
      expect(beside("Not closed here", "state != closed && priority == high")).toContain("Open");
      expect(beside("Resolved", "state == resolved")).toContain("Open");
    });
  });
  it("a saved filter covers the generated one in every language (U077, U069)", async () => {
    const m = {
      ...ticket,
      ui: {
        filter: [
          { label: "Overdue", where: "deadline < today", labels: { de: "Überfällig" } },
          { label: "Open shifts", where: "priority == high", labels: { de: "Offene Schichten" } },
        ],
      },
    };
    provideCatalogue("de", {
      "filter\u0004Open": "Offen",
      "filter\u0004Overdue": "Überfällig",
      "filter\u0004Mine": "Meine",
    });
    await setLanguage("de");
    expect(quickFilters(m, m.fields, ctx).map((q) => q.label)).toEqual([
      "Überfällig",
      "Offene Schichten",
      "Meine",
      "Archived",
    ]);
  });
});

describe("toggling", () => {
  const quick = quickFilters(ticket, ticket.fields, ctx);
  const open = quick.find((q) => q.key === "open")!;
  it("on replaces a clashing condition on the same field, off removes it", () => {
    const before: Cond[] = [
      { op: "is", f: "state", v: ["closed"] },
      { op: "search", v: "drill" },
    ];
    const on = toggleQuick(before, open);
    expect(on).toEqual([{ op: "search", v: "drill" }, open.conds[0]]);
    expect(isOn(on, open)).toBe(true);
    expect(toggleQuick(on, open)).toEqual([{ op: "search", v: "drill" }]);
  });
  it("matches values in any order", () => {
    expect(
      sameCond(
        { op: "is", f: "state", v: ["resolved", "new", "in_progress"] },
        open.conds[0] as Cond,
      ),
    ).toBe(true);
  });
  it("names a chip after its filter", () => {
    const dates = dateFilters(
      ticket.fields.find((x) => x.name === "opened_on")!,
      ctx,
    );
    const all: QuickFilter[] = [...quick, ...dates];
    expect(quickLabel(open.conds[0]!, all)).toBe("Open");
    expect(quickLabel({ op: "range", f: "deadline", max: "2026-11-14" }, all)).toBe("Overdue");
    expect(quickLabel(dates[2]!.conds[0]!, all)).toBe("Opened on: This month");
    expect(quickLabel({ op: "search", v: "x" }, all)).toBeUndefined();
  });
});

describe("days", () => {
  it("ranges around a day", () => {
    expect(rangeDays("today", "2026-11-15")).toEqual({ min: "2026-11-15", max: "2026-11-15" });
    // 15 Nov 2026 is a Sunday: the week from Monday 9 to Sunday 15, or Sunday 15 to Saturday 21.
    expect(rangeDays("week", "2026-11-15", 1)).toEqual({ min: "2026-11-09", max: "2026-11-15" });
    expect(rangeDays("week", "2026-11-15", 7)).toEqual({ min: "2026-11-15", max: "2026-11-21" });
    expect(rangeDays("month", "2026-02-10")).toEqual({ min: "2026-02-01", max: "2026-02-28" });
    expect(rangeDays("last30", "2026-11-15")).toEqual({ min: "2026-10-17", max: "2026-11-15" });
    expect(rangeDays("year", "2026-11-15")).toEqual({ min: "2026-01-01", max: "2026-12-31" });
  });
  it("today in a zone", () => {
    const late = new Date("2026-11-15T23:30:00Z");
    expect(todayIn("Europe/Berlin", late)).toBe("2026-11-16");
    expect(todayIn("UTC", late)).toBe("2026-11-15");
  });
  it("ranges go on the required date first, at most two fields", () => {
    expect(rangeFields(ticket.fields).map((x) => x.name)).toEqual(["opened_on", "deadline"]);
  });
});

describe("option fields", () => {
  it("the status first", () => {
    const m = model("x", [f("kind", "select", { options: ["a"] }), ...ticket.fields]);
    expect(optionFields(m, m.fields).map((x) => x.name)).toEqual(["state", "kind", "priority"]);
  });
});

describe("yes/no fields", () => {
  it("a hidden helper field is not offered, and does not take the place of one that is", () => {
    const fields = [
      f("price_followed", "bool", { ui: { hidden: true } }),
      f("seats_followed", "bool", { ui: { hidden: true } }),
      f("paying", "bool"),
      f("active", "bool"),
    ];
    expect(boolFields(fields).map((x) => x.name)).toEqual(["paying"]);
  });
});

describe("where", () => {
  const w = (s: string) => parseWhere(s, ticket, ctx);
  it("reads comparisons, is_set and yes/no fields", () => {
    expect(w('state != "closed" and active')).toEqual([
      { op: "isnot", f: "state", v: ["closed"] },
      { op: "bool", f: "active", v: true },
    ]);
    expect(w("deadline < today && !is_set(customer_id)")).toEqual([
      { op: "range", f: "deadline", max: "2026-11-14" },
      { op: "empty", f: "customer_id" },
    ]);
    expect(w("opened_on >= today-7")).toEqual([{ op: "range", f: "opened_on", min: "2026-11-08" }]);
    expect(w("is_set(priority)")).toEqual([{ op: "isnot", f: "priority", v: [""] }]);
    expect(w("!active")).toEqual([{ op: "bool", f: "active", v: false }]);
  });
  it("reads a date that must be set, as `!= null` or is_set, and matches only dated rows", () => {
    const set: Cond[] = [{ op: "isnot", f: "deadline", v: [""] }];
    expect(w("deadline != null")).toEqual(set);
    expect(w("is_set(deadline)")).toEqual(set);
    expect(w("deadline == null")).toEqual([{ op: "empty", f: "deadline" }]);
    const lk: Lookup = { refText: (_m, id) => id, refIds: () => [] };
    const dated = matchCond(set[0]!, { id: "1", deadline: "2026-12-31" }, ticket.fields, lk);
    const undated = matchCond(set[0]!, { id: "2", deadline: null }, ticket.fields, lk);
    expect([dated, undated]).toEqual([true, false]);
    // Kinds that still cannot say "not None" in the browser.
    expect(w("health_note != null")).toBeNull();
    expect(w("is_set(health_note)")).toBeNull();
  });
  it('reads a text that must differ (Contacts opens with name != "[erased]", U1)', () => {
    expect(w('subject != "[erased]"')).toEqual([{ op: "isnot", f: "subject", v: ["[erased]"] }]);
  });
  it("refuses what it cannot express", () => {
    expect(w("state == 'new' || priority == 'high'")).toBeNull();
    expect(w("(state == 'new' || priority == 'high')")).toBeNull();
    expect(w("nope == 1")).toBeNull();
    expect(w("assignee == $user")).toEqual([{ op: "is", f: "assignee", v: ["ada"] }]);
    expect(parseWhere("assignee == $user", ticket, { today: ctx.today })).toBeNull();
    expect(w("")).toBeNull();
  });
});

describe("defaultFilter", () => {
  const leave = model(
    "leave",
    [f("state", "select", { options: ["draft", "refused", "approved"] })],
    {
      ui: {
        filter: [
          { label: "Approved", where: "state = approved" },
          { label: "Not refused", where: "state != refused" },
        ],
        default_filter: "Not refused",
      },
    },
  );
  it("is the saved filter the model names", () => {
    expect(defaultFilter(leave, leave.fields, { today: "2026-11-17" })).toEqual([
      { op: "isnot", f: "state", v: ["refused"] },
    ]);
  });
  it("is one chip with the filter's name when it leaves out two values", () => {
    const both = {
      ...leave,
      fields: [f("state", "select", { options: ["draft", "refused", "approved", "cancelled"] })],
      ui: {
        ...leave.ui,
        filter: [{ label: "Not refused", where: "state != refused && state != cancelled" }],
      },
    };
    const conds = defaultFilter(both, both.fields, { today: "2026-11-17" })!;
    expect(conds).toEqual([{ op: "isnot", f: "state", v: ["refused", "cancelled"] }]);
    expect(quickLabel(conds[0]!, quickFilters(both, both.fields, { today: "2026-11-17" }))).toBe(
      "Not refused",
    );
  });
  it("is nothing without the hint, or when the field is not shown", () => {
    const plain = { ...leave, ui: { ...leave.ui, default_filter: undefined } };
    expect(defaultFilter(plain, plain.fields, { today: "2026-11-17" })).toBeNull();
    expect(defaultFilter(leave, [], { today: "2026-11-17" })).toBeNull();
  });
  it("is nothing for a reader who sees its field masked (an agent cannot filter on it)", () => {
    const masked = { ...leave, fields: leave.fields.map((x) => ({ ...x, masked: true })) };
    expect(defaultFilter(masked, masked.fields, { today: "2026-11-17" })).toBeNull();
  });
});

describe("what is open or overdue does not depend on what a person may do (U151)", () => {
  const documents = (actions: Command[]) =>
    model(
      "documents_document",
      [
        f("title", "text", { required: true }),
        f("state", "select", {
          options: ["draft", "published", "archived"],
          governed: true,
          ui: { tones: { published: "ok" } },
        }),
        f("expires_on", "date", { ui: { warn_before_days: 30 } }),
      ],
      { actions },
    );
  const manager = documents([
    act("publish", "draft", "published"),
    act("archive", "published", "archived"),
  ]);
  const employee = documents([act("publish", "draft", "published")]);
  const expired = (m: ModelMeta) =>
    quickFilters(m, m.fields, ctx).find((q) => q.kind === "overdue");

  it("asks for drafts and published documents that expired, whoever asks", () => {
    expect(expired(manager)?.label).toBe("Expired");
    expect(expired(manager)?.conds).toEqual([
      { op: "range", f: "expires_on", max: "2026-11-14" },
      { op: "is", f: "state", v: ["draft", "published"] },
    ]);
    expect(expired(employee)?.conds).toEqual(expired(manager)?.conds);
    expect(expired(documents([]))?.conds).toEqual(expired(manager)?.conds);
  });

  it("keeps a request open for the employee who asked", () => {
    const leave = (actions: Command[]) =>
      model(
        "leave",
        [
          f("state", "select", {
            options: ["draft", "requested", "approved", "refused"],
            governed: true,
          }),
        ],
        { actions },
      );
    const asks = leave([act("request", "draft", "requested")]);
    expect(openStates(asks)?.states).toEqual(["draft", "requested"]);
  });
});

describe("a record that is over is neither open nor overdue, whatever its colour", () => {
  // The tones the packages give: a closed ticket and a cancelled task are "neutral".
  const helpdesk = model(
    "helpdesk_ticket",
    [
      f("subject", "text", { required: true }),
      f("state", "select", {
        options: ["open", "in_progress", "resolved", "closed"],
        governed: true,
        ui: { tones: { open: "neutral", closed: "neutral" } },
      }),
      f("due_on", "date"),
    ],
    {
      actions: [
        { ...act("take", "open", "in_progress"), ui: { primary: true } },
        { ...act("resolve", "in_progress", "resolved"), ui: { primary: true } },
        { ...act("close", "resolved", "closed"), ui: { primary: true } },
      ],
    },
  );
  const task = model(
    "projects_task",
    [
      f("state", "select", {
        options: ["todo", "doing", "done", "cancelled"],
        governed: true,
        ui: { tones: { done: "ok", cancelled: "neutral" } },
      }),
      f("due_on", "date"),
    ],
    {
      actions: [
        { ...act("start", "todo", "doing"), ui: { primary: true } },
        { ...act("cancel", "todo", "cancelled") },
        { ...act("reopen", "cancelled", "todo"), ui: { primary: true } },
      ],
    },
  );
  const of = (m: ModelMeta, key: string) =>
    quickFilters(m, m.fields, ctx).find((q) => q.key === key)?.conds;

  it("keeps the closed ticket out of Open and out of Overdue", () => {
    expect(openStates(helpdesk)?.states).toEqual(["open", "in_progress", "resolved"]);
    expect(of(helpdesk, "overdue")).toContainEqual({
      op: "is",
      f: "state",
      v: ["open", "in_progress"],
    });
  });

  it("keeps a cancelled task out although it can be reopened", () => {
    expect(openStates(task)?.states).toEqual(["todo", "doing"]);
    expect(of(task, "overdue")).toContainEqual({ op: "is", f: "state", v: ["todo", "doing"] });
  });

  it("offers no Overdue where only a draft could be late", () => {
    const entry = model(
      "accounting_move",
      [
        f("state", "select", {
          options: ["draft", "posted", "cancelled", "reversed"],
          governed: true,
          ui: { tones: { posted: "ok", cancelled: "neutral", reversed: "neutral" } },
        }),
        f("due_on", "date"),
      ],
      { actions: [{ ...act("post", "draft", "posted"), ui: { primary: true } }] },
    );
    expect(openStates(entry)?.states).toEqual(["draft"]);
    expect(of(entry, "overdue")).toBeUndefined();
  });

  it("still waits for a trip that has ended, which no colour calls over", () => {
    const trip = model("mileage_trip", [
      f("state", "select", {
        options: ["recording", "ended", "confirmed"],
        governed: true,
        ui: { tones: { confirmed: "ok" } },
      }),
    ]);
    expect(waitingStates(trip, trip.fields[0]!)).toEqual(["recording", "ended"]);
  });
});
