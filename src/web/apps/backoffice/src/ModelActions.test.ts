// U66: a command of the model as a whole (`whole_model`) is offered by the list, never by the
// record panel: `outbound_mail.send` and `process` take no record id.
import { expect, it } from "vite-plus/test";
import type { Command, ModelMeta } from "./api.ts";
import { modelActions } from "./ModelActions.tsx";
import { nextActions } from "./presentation.ts";

const cmd = (id: string, more: Partial<Command> = {}): Command => ({
  id,
  description: "",
  needs_approval: false,
  ...more,
});

const mail: ModelMeta = {
  name: "outbound_mail",
  description: "",
  can_create: false,
  can_update: false,
  can_delete: false,
  fields: [
    {
      name: "status",
      description: "",
      class: "none",
      personal_data: false,
      kind: "select",
      required: false,
      options: ["queued", "sending", "sent", "failed", "cancelled"],
    },
  ],
  actions: [
    cmd("outbound_mail.send", { needs_approval: true, whole_model: true }),
    cmd("outbound_mail.process", { whole_model: true }),
    cmd("outbound_mail.retry", { field: "status", from: "failed", to: "queued" }),
  ],
};

it("leaves the commands of the whole model out of a record's actions", () => {
  const next = nextActions(mail, { id: "m1", status: "failed" });
  const ids = [next.primary, ...next.secondary, ...next.danger]
    .filter((a): a is Command => !!a)
    .map((a) => a.id);
  expect(ids).toContain("outbound_mail.retry");
  expect(ids).not.toContain("outbound_mail.send");
  expect(ids).not.toContain("outbound_mail.process");
});

it("offers them on the list", () => {
  expect(modelActions(mail).map((a) => a.id)).toEqual([
    "outbound_mail.send",
    "outbound_mail.process",
  ]);
});

it("offers an action from any state that asks something again where it leads", () => {
  // Correct price (equipment): a price can be wrong twice.
  const priced: ModelMeta = {
    ...mail,
    name: "equipment_item",
    fields: [{ ...mail.fields[0]!, name: "price_status", options: ["as_added", "corrected"] }],
    actions: [
      cmd("equipment_item.correct_price", {
        field: "price_status",
        to: "corrected",
        ui: { needs: ["new_price"] },
      }),
      cmd("equipment_item.mark", { field: "price_status", to: "corrected" }),
    ],
  };
  const at = (price_status: string) => {
    const next = nextActions(priced, { id: "i1", price_status });
    return [next.primary, ...next.secondary, ...next.danger].flatMap((a) => (a ? [a.id] : []));
  };
  expect(at("as_added")).toEqual(["equipment_item.correct_price", "equipment_item.mark"]);
  // The one that asks nothing would change nothing.
  expect(at("corrected")).toEqual(["equipment_item.correct_price"]);
});
