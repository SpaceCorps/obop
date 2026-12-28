// The till's overview: what needs attention and the lists, with the register as its button. A sale
// is rung up there, not typed into a blank form (U015).
import { t } from "@obop/ui";
import { AppOverview, type AppOverviewProps } from "../../AppOverview.tsx";
import { href } from "../../route.ts";
import { Button } from "../../ui.tsx";

export function PosHome({ register, ...p }: AppOverviewProps & { register: string }) {
  return (
    <AppOverview
      {...p}
      actions={
        <Button
          variant="primary"
          icon="pos"
          onClick={() => (location.hash = href({ app: p.app.id, model: register }))}
        >
          {t("Open the register")}
        </Button>
      }
    />
  );
}
