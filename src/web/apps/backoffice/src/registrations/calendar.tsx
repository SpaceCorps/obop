import { lazy } from "react";
import { t } from "@obop/ui";
import { registerAppPages } from "../extensions.ts";
import { href } from "../route.ts";

const Calendar = lazy(() => import("../apps/calendar/Calendar.tsx"));
registerAppPages("calendar", {
  home: () => href({ app: "calendar", model: "calendar" }),
  use: (ctx) => {
    if (!ctx) return {};
    const current = ctx.route.model || "calendar";
    const pages = [
      ["calendar", t("My calendar")],
      ["team", t("Team availability")],
      ["preferences", t("Calendar settings")],
    ] as const;
    return {
      nav: (
        <>
          {pages.map(([model, label]) => (
            <a
              key={model}
              href={href({ app: "calendar", model })}
              aria-current={current === model ? "page" : undefined}
            >
              {label}
            </a>
          ))}
        </>
      ),
      page: <Calendar key={current} page={current} />,
      title: pages.find(([model]) => model === current)?.[1] ?? t("Calendar"),
    };
  },
});
