import { lazy } from "react";
import { registerAppPages } from "../extensions.ts";
import { OVERVIEW } from "../route.ts";
const Observability = lazy(() =>
  import("../observability/Observability.tsx").then((m) => ({ default: m.Observability })),
);
registerAppPages("observability", {
  use: (ctx) =>
    ctx && (!ctx.route.model || ctx.route.model === OVERVIEW)
      ? { page: <Observability />, overview: true }
      : {},
});
