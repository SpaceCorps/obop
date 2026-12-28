// What the overview and the sidebar call open and overdue: a lost record is not open, a period
// that is over is not late, an expiry date says so, and drafts alone are never "Overdue".
import { describe, expect, it } from "vite-plus/test";
import type { Command, FieldMeta, ModelMeta } from "./api.ts";
import { quickFilters as listFilters } from "./filters.ts";
import { dueFieldOf, openStates, quickFilters } from "./quickFilters.ts";

const f = (name: string, kind: FieldMeta["kind"], more: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  description: "",
  class: "none",
  personal_data: false,
  kind,
  required: false,
  ...more,
});
const act = (
  id: string,
  field: string,
  from: string | null,
  to: string,
  ui: Command["ui"] = { primary: true },
): Command => ({
  id: `m.${id}`,
  description: "",
  needs_approval: false,
  field,
  from,
  to,
  ui,
});
const status = (options: string[], tones: Record<string, "ok" | "bad" | "info" | "neutral"> = {}) =>
  f("state", "select", { options, governed: true, ui: { tones } });
const model = (fields: FieldMeta[], actions: Command[]): ModelMeta => ({
  name: "m",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions,
});
const keys = (m: ModelMeta) => quickFilters(m, "ada", "2026-12-24").map((q) => q.key);
const labels = (m: ModelMeta) => quickFilters(m, "ada", "2026-12-24").map((q) => q.label);

describe("open states", () => {
  it("leave out a lost lead although it can still be marked won", () => {
    const lead = model(
      [status(["new", "qualified", "won", "lost"], { lost: "bad" })],
      [
        act("qualify", "state", "new", "qualified"),
        act("mark_won", "state", null, "won"),
        act("mark_lost", "state", null, "lost", { danger: true }),
      ],
    );
    expect(openStates(lead)).toEqual(["new", "qualified"]);
  });

  it("keep a failed message that a retry sends again", () => {
    const mail = model(
      [status(["queued", "sent", "failed"], { failed: "bad" })],
      [act("send", "state", "queued", "sent"), act("retry", "state", "failed", "sent")],
    );
    expect(openStates(mail)).toEqual(["queued", "failed"]);
  });
});

describe("overdue", () => {
  const request = (dates: FieldMeta[]) =>
    model(
      [status(["draft", "submitted", "approved"]), ...dates],
      [
        act("submit", "state", "draft", "submitted"),
        act("approve", "state", "submitted", "approved"),
      ],
    );

  it("is not the last day of a holiday or of a period", () => {
    expect(keys(request([f("end_on", "date")]))).not.toContain("overdue");
  });

  it("goes by the date it is due, not by the end of the period", () => {
    const vat = request([f("end_on", "date"), f("due_on", "date")]);
    expect(dueFieldOf(vat)?.name).toBe("due_on");
    expect(labels(vat)).toContain("Overdue");
  });

  it("is Expired for an expiry date", () => {
    expect(labels(request([f("valid_until", "date")]))).toContain("Expired");
  });

  it("is not offered where only drafts are open", () => {
    const invoice = model(
      [status(["draft", "posted", "cancelled"]), f("due_date", "date")],
      [act("post", "state", "draft", "posted")],
    );
    expect(keys(invoice)).toContain("open");
    expect(keys(invoice)).not.toContain("overdue");
    const shown = listFilters(invoice, invoice.fields, { today: "2026-12-24" });
    expect(shown.map((q) => q.key)).toEqual(["open"]);
  });
});

describe("a lead past its closing day (U210)", () => {
  const lead = model(
    [
      status(["new", "qualified", "won", "lost"], { won: "ok", lost: "bad" }),
      f("expected_close", "date", { ui: { warn_before_days: 7 } }),
    ],
    [
      act("qualify", "state", "new", "qualified"),
      act("mark_won", "state", null, "won"),
      act("mark_lost", "state", null, "lost", { danger: true }),
    ],
  );

  it("is offered as Overdue for the leads that are still open", () => {
    const late = quickFilters(lead, "ada", "2026-12-24").find((q) => q.key === "overdue")!;
    expect(late.label).toBe("Overdue");
    expect(late.filter).toEqual([
      { field: "state", op: "in", value: ["new", "qualified"] },
      { field: "expected_close", op: "lte", value: "2026-12-23" },
    ]);
    const shown = listFilters(lead, lead.fields, { today: "2026-12-24" });
    expect(shown.map((q) => q.key)).toContain("overdue");
  });
});

describe("overdue records (U151)", () => {
  const documents = model(
    [
      status(["draft", "published", "archived"], { published: "ok" }),
      f("expires_on", "date", { ui: { warn_before_days: 30 } }),
    ],
    [act("publish", "state", "draft", "published")],
  );

  it("include a published document that expired, under Expired", () => {
    const expired = quickFilters(documents, "ada", "2026-12-24").find((q) => q.key === "overdue")!;
    expect(expired.filter).toContainEqual({
      field: "state",
      op: "in",
      value: ["draft", "published"],
    });
    expect(expired.label).toContain("Expired");
  });
});

describe("a record that is over", () => {
  const order = model(
    [
      status(["draft", "ordered", "received", "cancelled"], {
        received: "ok",
        cancelled: "neutral",
      }),
      f("due_on", "date"),
    ],
    [act("order", "state", "draft", "ordered"), act("receive", "state", "ordered", "received")],
  );

  it("is not counted as open or overdue by the sidebar, also in a neutral colour", () => {
    expect(openStates(order)).toEqual(["draft", "ordered"]);
    const late = quickFilters(order, "ada", "2026-12-24").find((q) => q.key === "overdue")!;
    expect(late.filter).toContainEqual({
      field: "state",
      op: "in",
      value: ["draft", "ordered"],
    });
  });
});
