// eCommerce and Website get a page for the settings of the public site (apps/ecommerce/
// ShopSettings.tsx): the shop's name and footer, the ways to pay, the checkout and the legal
// pages. A website without a shop has only the first part.
import { lazy } from "react";
import { t } from "@obop/ui";
import { registerAppPages, type AppCtx, type AppPagesResult } from "../extensions.ts";
import { href } from "../route.ts";

const ShopSettings = lazy(() =>
  import("../apps/ecommerce/ShopSettings.tsx").then((m) => ({ default: m.ShopSettings })),
);

/** The route name of the settings page inside the eCommerce and Website apps. */
const SETTINGS = "shop-settings";

function settingsPage(ctx: AppCtx, label: string): AppPagesResult {
  const on = ctx.route.model === SETTINGS;
  return {
    navAfter: [
      {
        key: SETTINGS,
        label,
        href: href({ app: ctx.app.id, model: SETTINGS }),
        title: t("Name, footer, ways to pay and checkout of the public site."),
        current: on,
      },
    ],
    page: on ? <ShopSettings /> : null,
  };
}

registerAppPages("ecommerce", {
  use: (ctx) => (ctx ? settingsPage(ctx, t("Shop settings")) : {}),
});
registerAppPages("website", {
  use: (ctx) => (ctx ? settingsPage(ctx, t("Site settings")) : {}),
});
