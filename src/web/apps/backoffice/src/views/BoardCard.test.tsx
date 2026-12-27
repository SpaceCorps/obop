// @vitest-environment jsdom
// What a card of a board says about its record.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "../api.ts";
import type { BoardLayout } from "./board.ts";
import { BoardCard, type BoardCardProps } from "./BoardCard.tsx";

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

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

async function show(
  fields: FieldMeta[],
  row: Row,
  layout: Partial<BoardLayout>,
  over: Partial<BoardCardProps> = {},
) {
  const model: ModelMeta = {
    name: "campaign",
    description: "",
    can_create: true,
    can_update: true,
    can_delete: true,
    fields,
    actions: [],
  };
  await act(async () => {
    root.render(
      <BoardCard
        model={model}
        fields={fields}
        row={row}
        layout={{ title: [], subtitle: [], badges: [], facts: [], ...layout }}
        ctx={{}}
        title="Autumn news"
        selected={false}
        draggable={false}
        dragging={false}
        menu={[]}
        menuLabel="More"
        onOpen={() => {}}
        {...over}
      />,
    );
  });
}
const text = (selector: string) => container.querySelector(selector)?.textContent;

describe("the dates of a card", () => {
  const fields = [
    field("name", { required: true }),
    field("planned_on", { kind: "date" }),
    field("sent_on", { kind: "date" }),
  ];
  const row = { id: "c", name: "Autumn", planned_on: "2026-12-24", sent_on: "2026-11-26" };

  it("names every date after the first", async () => {
    await show(fields, row, { date: "planned_on", facts: ["sent_on"] });
    expect(text(".kfacts")).toBe("Sent on Nov 26");
    await show(fields, row, { facts: ["planned_on", "sent_on"] });
    expect(text(".kfacts")).toBe("Dec 24 · Sent on Nov 26");
  });
});

describe("the colour of a card's date", () => {
  const fields = [
    field("state", {
      kind: "select",
      options: ["draft", "published", "archived"],
      ui: { tones: { published: "ok" } },
    }),
    field("expires_on", { kind: "date", ui: { warn_before_days: 30 } }),
  ];
  const row = (state: string) => ({ id: "d", state, expires_on: "2020-01-01" });

  it("is red for a published record past its date, also where no step of it may be run", async () => {
    await show(fields, row("published"), { date: "expires_on" }, { finished: true });
    expect(text(".kdate.bad")).toBeTruthy();
    await show(fields, row("archived"), { date: "expires_on" });
    expect(container.querySelector(".kdate.bad")).toBeNull();
  });
});

describe("the people on a card", () => {
  it("names a manager, and a second person, by their field", async () => {
    // "campaign" is the model the card is drawn for: a link to its own kind of record.
    const reports = [
      field("name", { required: true }),
      field("job_title"),
      field("reports_to_id", { kind: "ref", to: "campaign" }),
    ];
    await show(
      reports,
      { id: "e", name: "Amélie", job_title: "Shop manager", reports_to_id: "h1" },
      { facts: ["job_title", "reports_to_id"] },
      { ctx: { refText: () => "Klara Brandt" } },
    );
    expect(text(".kfacts")).toBe("Shop manager · Reports to Klara Brandt");
    expect(container.querySelector(".kfacts")!.getAttribute("title")).toBe(text(".kfacts"));

    const ticket = [field("requester_name"), field("assignee")];
    await show(
      ticket,
      { id: "t", requester_name: "Mette Olsen", assignee: "jonas.weber" },
      { subtitle: ["requester_name"], facts: ["assignee"] },
    );
    expect(text(".ksub")).toBe("Mette Olsen");
    expect(text(".kfacts")).toBe("Assignee jonas.weber");
  });
});

describe("the next step on a card", () => {
  const fields = [field("amount", { kind: "money" }), field("due_on", { kind: "date" })];
  const next = { label: "Confirm", run: () => {}, busy: false };

  it("stands at the end of the foot, after the amount, whatever else is there", async () => {
    await show(fields, { id: "o", amount: 100 }, { money: "amount" }, { next });
    expect(container.querySelector(".kfoot")!.lastElementChild!.textContent).toBe("Confirm");
    expect(container.querySelector(".knext")!.className).toBe("btn small knext");
  });

  it("leaves an amount without a date at the end of the card, unless the step stands there", async () => {
    const css = readFileSync(join(import.meta.dirname, "../kanban.css"), "utf8");
    const rules = [...css.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g)];
    const pushed = (el: Element) =>
      rules.some((r) => r[2]!.includes("margin-inline-start: auto") && el.matches(r[1]!.trim()));
    const money = () => container.querySelector(".kmoney")!;
    await show(fields, { id: "o", amount: 100 }, { money: "amount" });
    expect(pushed(money())).toBe(true);
    await show(fields, { id: "o", amount: 100 }, { money: "amount" }, { next });
    expect(pushed(money())).toBe(false);
    expect(pushed(container.querySelector(".knext")!)).toBe(true);
  });
});

describe("a title that names the customer", () => {
  const fields = [field("customer_id", { kind: "ref", to: "party" }), field("ref")];
  const ctx = { refText: () => "Hotel Vier Jahreszeiten" };

  it("is not repeated on the line below it", async () => {
    await show(
      fields,
      { id: "i", customer_id: "p1", ref: "Order 12" },
      {
        subtitle: ["customer_id"],
        facts: ["customer_id", "ref"],
        titleTemplate: "Draft · {customer_id}",
      },
      { ctx },
    );
    expect(container.querySelector(".ksub")).toBeNull();
    expect(text(".kfacts")).toBe("Order 12");
  });
});
