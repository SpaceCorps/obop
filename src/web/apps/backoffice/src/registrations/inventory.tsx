// Inventory: its home has the warehouse jobs (receive goods, move stock, scrap) as buttons; the
// Stock list offers "Receive goods" too (apps/inventory/StockPage.tsx); and a stock item has "Count
// stock", which books the difference as a stock count move, and when it is low "Order more", which
// drafts a purchase order (Purchase installed).
import { lazy } from "react";
import { t } from "@obop/ui";
import {
  registerAppPages,
  registerModelPage,
  registerRecordExtension,
  type RecordExtProps,
} from "../extensions.ts";
import { appHome } from "../nav.ts";
import { OVERVIEW, isOverview } from "../route.ts";
import { CountStockAction } from "../apps/inventory/CountStock.tsx";
import { OrderMoreAction } from "../apps/inventory/OrderMore.tsx";
import { StartsAtZero, StockPage } from "../apps/inventory/StockPage.tsx";

const InventoryHome = lazy(() =>
  import("../apps/inventory/InventoryHome.tsx").then((m) => ({ default: m.InventoryHome })),
);

registerAppPages("inventory", {
  use: (ctx) => {
    if (!ctx) return {};
    // The overview, and the app's own address when the overview is where it opens (the launcher).
    const home =
      isOverview(ctx.route) || (!ctx.route.model && appHome(ctx.app.module) === OVERVIEW);
    if (!home) return {};
    return { page: <InventoryHome app={ctx.app} route={ctx.route} go={ctx.go} />, overview: true };
  },
});

registerModelPage("inventory_item", StockPage);
registerRecordExtension("inventory_item", {
  actions: [CountStockAction, OrderMoreAction],
  sections: [StartsAtZero],
});

/** Who goes on with a draft move, for someone who may not validate it (U136). */
function WhoValidates({ model, row }: RecordExtProps) {
  if (row.state !== "draft" || model.actions.some((a) => a.id === "inventory_move.validate"))
    return null;
  return (
    <p className="hint rec-note">{t("A stock manager validates it before the stock changes.")}</p>
  );
}
registerRecordExtension("inventory_move", { panels: [WhoValidates] });
