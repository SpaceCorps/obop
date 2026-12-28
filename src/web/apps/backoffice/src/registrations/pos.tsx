// The Point of Sale opens on its register: the cashier screen with the product grid, the cart and
// the payment (apps/pos/PosTerminal.tsx). Sessions, sales and tills stay in the sidebar, and the
// overview's button opens the register too (apps/pos/PosHome.tsx).
import { lazy, Suspense } from "react";
import { t } from "@obop/ui";
import { registerAppPages, registerRecordExtension, type RecordExtProps } from "../extensions.ts";
import { href, isOverview } from "../route.ts";
import type { App } from "../Chrome.tsx";

const PosRegister = lazy(() =>
  import("../apps/pos/PosTerminal.tsx").then((m) => ({ default: m.PosRegister })),
);
const PosHome = lazy(() => import("../apps/pos/PosHome.tsx").then((m) => ({ default: m.PosHome })));

// A paid or refunded sale offers its receipt again, for the customer who asks later (U011).
const ReceiptReprint = lazy(() =>
  import("../apps/pos/ReceiptReprint.tsx").then((m) => ({ default: m.ReceiptReprint })),
);
function PrintReceipt(p: RecordExtProps) {
  return (
    <Suspense fallback={null}>
      <ReceiptReprint {...p} />
    </Suspense>
  );
}
registerRecordExtension("pos_order", { actions: [PrintReceipt] });

/** The route name of the register inside the Point of Sale app: `#/pos/register`. */
const REGISTER = "register";

const hasRegister = (app: App) =>
  ["pos_session", "pos_order", "pos_order_line", "pos_payment", "pos_config"].every((n) =>
    app.module.models.some((m) => m.name === n),
  );

registerAppPages("pos", {
  home: (app) => (hasRegister(app) ? href({ app: app.id, model: REGISTER }) : undefined),
  use: (ctx) => {
    if (!ctx || !hasRegister(ctx.app)) return {};
    const on = ctx.route.model === "" || ctx.route.model === REGISTER;
    const overview = isOverview(ctx.route);
    return {
      navBefore: [
        {
          key: REGISTER,
          label: t("Register"),
          href: href({ app: ctx.app.id, model: REGISTER }),
          title: t("Ring up sales at the till"),
          current: on,
        },
      ],
      page: on ? (
        <PosRegister app={ctx.app} go={ctx.go} />
      ) : overview ? (
        <PosHome app={ctx.app} route={ctx.route} go={ctx.go} register={REGISTER} />
      ) : null,
      overview,
    };
  },
});
