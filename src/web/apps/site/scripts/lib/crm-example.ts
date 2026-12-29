import type { Messages } from "../../i18n/types.ts";

// One example for the order, its draft invoice and the plain Markdown copy.
export function crmExample(d: Messages["discovery"]) {
  const items = [
    { label: d.desks, quantity: 2, price: 200 },
    { label: d.chairs, quantity: 4, price: 75 },
    { label: d.setup, quantity: 1, price: 100 },
  ];
  return {
    customer: "Northwind Studio",
    steps: [d.won, d.quote, d.confirm, d.post],
    documents: [
      { title: d.order, path: "/apps/sales/", image: "/crm-order.png" },
      { title: d.draft, path: "/apps/invoicing/", image: "/crm-draft.png" },
    ],
    lines: items.map(({ label, quantity, price }) => ({
      label: `${label} · ${quantity} × €${price}`,
      value: `€${quantity * price}`,
    })),
    total: `€${items.reduce((sum, item) => sum + item.quantity * item.price, 0)}`,
  };
}
