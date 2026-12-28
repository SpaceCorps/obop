// The Stock list of Inventory: the generic page with "Receive goods", the job that brings stock in,
// as its button and as the first step of an empty page (U131). An item made by hand starts at 0,
// which the new form says.
import { useState } from "react";
import { t } from "@obop/ui";
import { useData } from "../../data.tsx";
import type { ModelPageProps, RecordSectionProps } from "../../extensions.ts";
import { ModelPage } from "../../ModelPage.tsx";
import { Button } from "../../ui.tsx";
import { MoveDialog } from "./MoveDialog.tsx";
import { MOVE } from "./moves.ts";

export function StockPage(p: ModelPageProps) {
  const d = useData();
  const [receiving, setReceiving] = useState(false);
  const receive = d.models.get(MOVE)?.model.can_create ? () => setReceiving(true) : undefined;
  return (
    <>
      <ModelPage
        {...p}
        extra={
          receive && (
            <Button icon="download" onClick={receive}>
              {t("Receive goods")}
            </Button>
          )
        }
        firstStep={
          receive && {
            hint: t("Stock comes in when you receive goods."),
            label: t("Receive goods"),
            onClick: receive,
          }
        }
      />
      {receiving && <MoveDialog kind="receipt" onClose={() => setReceiving(false)} />}
    </>
  );
}

/** In the form of a new item: where its quantity comes from. */
export function StartsAtZero({ creating }: RecordSectionProps) {
  if (!creating) return null;
  return (
    <section className="fsec plain">
      <p className="hint">{t("A new item starts at 0. Receive goods to fill it.")}</p>
    </section>
  );
}
