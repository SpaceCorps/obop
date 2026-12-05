import { DETAIL_MAX } from "../../core/details.ts";
import { t } from "../../i18n/index.ts";
import { DetailRow } from "../components/DetailRow.tsx";
import { InlineText } from "../components/InlineText.tsx";

/**
 * From or To of a trip: the label at the left and the place, typed in place, at the right ("Not
 * given" while there is none), as on Manual add and a trip's screen.
 */
export function PlaceRow({
  field,
  value,
  onChange,
  editable = true,
  error,
  testID,
  inputTestID,
}: {
  field: "from" | "to";
  /** The place, `null` for none. */
  value: string | null;
  onChange: (text: string) => void;
  editable?: boolean;
  /** A problem said under the row. */
  error?: string;
  /** Of the row. */
  testID?: string;
  /** Of the field. */
  inputTestID: string;
}) {
  const label = t(field === "from" ? "details.from" : "details.to");
  return (
    <DetailRow label={label} error={error} testID={testID}>
      <InlineText
        value={value}
        placeholder={t("trip.none")}
        label={label}
        onChange={onChange}
        look="value"
        maxLength={DETAIL_MAX[field]}
        editable={editable}
        testID={inputTestID}
      />
    </DetailRow>
  );
}
