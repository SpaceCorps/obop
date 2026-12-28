// eCommerce and Website get a page for the settings of the public site (apps/ecommerce/
// ShopSettings.tsx): the shop's name and footer, the ways to pay, the checkout and the legal
// pages. A website without a shop has only the first part. The shop's overview has "New listing"
// as its button (apps/ecommerce/ShopHome.tsx).
import { lazy } from "react";
import { t } from "@obop/ui";
import { registerAppPages, type AppCtx, type AppPagesResult } from "../extensions.ts";
import { appHome } from "../nav.ts";
import { OVERVIEW, href, isOverview } from "../route.ts";

const ShopSettings = lazy(() =>
  import("../apps/ecommerce/ShopSettings.tsx").then((m) => ({ default: m.ShopSettings })),
);
const ShopHome = lazy(() =>
  import("../apps/ecommerce/ShopHome.tsx").then((m) => ({ default: m.ShopHome })),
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
  use: (ctx) => {
    if (!ctx) return {};
    const settings = settingsPage(ctx, t("Shop settings"));
    const home =
      isOverview(ctx.route) || (!ctx.route.model && appHome(ctx.app.module) === OVERVIEW);
    if (!home) return settings;
    const page = <ShopHome app={ctx.app} route={ctx.route} go={ctx.go} />;
    return { ...settings, page, overview: true };
  },
});
registerAppPages("website", {
  use: (ctx) => (ctx ? settingsPage(ctx, t("Site settings")) : {}),
});
