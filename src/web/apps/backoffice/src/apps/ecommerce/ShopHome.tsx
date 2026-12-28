// The shop's overview: what needs attention and the lists, with "New listing" as its button. An
// order comes from the shop's checkout and a payment from a provider or an order's "Mark paid", so
// neither is what the person starts here (U015).
import { inSentence, t } from "@obop/ui";
import { AppOverview, type AppOverviewProps } from "../../AppOverview.tsx";
import { useData } from "../../data.tsx";
import { modelTitle } from "../../labels.ts";
import { href } from "../../route.ts";
import { Button } from "../../ui.tsx";

const LISTING = "ecommerce_listing";

export function ShopHome(p: AppOverviewProps) {
  const d = useData();
  const listing = d.models.get(LISTING)?.model;
  const actions = listing?.can_create ? (
    <Button
      variant="primary"
      icon="plus"
      onClick={() => (location.hash = href({ app: p.app.id, model: LISTING, id: "new" }))}
    >
      {t("New {model}", { model: inSentence(modelTitle(listing, p.app.module.id)) })}
    </Button>
  ) : undefined;
  return <AppOverview {...p} actions={actions} />;
}
