// A total in several currencies, on one line: the company's currency, or else the first one, and a
// button that shows the others (docs/brand/LOCALIZATION.md). Currencies are never added together,
// and every subtotal is in the accessible text also while it is out of sight.
import { useState } from "react";
import { fmt, getCurrency, t } from "@obop/ui";

/** From this many currencies on, the others wait behind a button. */
const FOLD = 3;

export function MoneySums({ parts }: { parts: readonly (readonly [string, number])[] }) {
  const [open, setOpen] = useState(false);
  const own = getCurrency();
  const all = [...parts].sort((a, b) => Number(b[0] === own) - Number(a[0] === own));
  const folds = all.length >= FOLD;
  return (
    <span className={`sums${folds && !open ? " one" : ""}`}>
      {all.map(([currency, n], i) => (
        <span key={currency} className={folds && !open && i > 0 ? "sr-only" : undefined}>
          {fmt.money(n, currency || undefined)}
        </span>
      ))}
      {folds && (
        <button
          type="button"
          className="linkbtn"
          aria-expanded={open}
          onClick={(e) => {
            // A group head and a board column answer a click of their own.
            e.stopPropagation();
            setOpen(!open);
          }}
        >
          {open
            ? t("Show fewer")
            : t("{count, plural, one {+# more currency} other {+# more currencies}}", {
                count: all.length - 1,
              })}
        </button>
      )}
    </span>
  );
}
