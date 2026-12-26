// The starting points of an empty chat: questions about the apps this person has, so that the first
// screen shows what the assistant is good for. A question stands on one command, and it is offered
// only when the app is on the person's launcher, the command is one they may call and the assistant
// is not kept out of that module.
import { useEffect, useState } from "react";
import { t } from "@obop/ui";
import { mayCall } from "../approvals/planApi.ts";

/** The most questions about apps; one more asks what the assistant can do. */
const MOST = 3;

type Starter = { app: string; command: string; ask: () => string };

/** In the order they are offered: money first, then the work that waits. */
const STARTERS: readonly Starter[] = [
  { app: "invoicing", command: "invoice.list", ask: () => t("Which invoices are overdue?") },
  { app: "crm", command: "lead.list", ask: () => t("Show my open leads as a table") },
  {
    app: "sales",
    command: "sale_order.list",
    ask: () => t("Which quotes are still waiting for an answer?"),
  },
  {
    app: "helpdesk",
    command: "helpdesk_ticket.list",
    ask: () => t("Which tickets have been open the longest?"),
  },
  {
    app: "projects",
    command: "projects_task.list",
    ask: () => t("Which tasks are due this week?"),
  },
  {
    app: "inventory",
    command: "inventory_item.list",
    ask: () => t("What is running low in stock?"),
  },
  {
    app: "purchase",
    command: "purchase_order.list",
    ask: () => t("Which purchase orders have not arrived yet?"),
  },
  {
    app: "expenses",
    command: "expenses_expense.list",
    ask: () => t("Which expenses are not settled yet?"),
  },
  {
    app: "appointments",
    command: "appointments_appointment.list",
    ask: () => t("Which appointments are booked this week?"),
  },
];

/** The questions to offer, in the person's language; empty until it is known what they may do. */
export function useStarters(
  token: string,
  apps: readonly string[],
  keptOut: readonly string[] = [],
): string[] {
  const [offered, setOffered] = useState<readonly Starter[] | null>(null);
  const mine = apps.filter((a) => !keptOut.includes(a)).join(" ");
  useEffect(() => {
    let live = true;
    const has = new Set(mine.split(" "));
    void Promise.all(
      STARTERS.map(async (s) => has.has(s.app) && (await mayCall(token, s.command))),
    ).then((may) => live && setOffered(STARTERS.filter((_, i) => may[i]).slice(0, MOST)));
    return () => {
      live = false;
    };
  }, [token, mine]);
  return offered ? [...offered.map((s) => s.ask()), t("What can you help me with?")] : [];
}
