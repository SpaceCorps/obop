import { DETAIL_MAX } from "../../core/details.ts";
import type { Trip } from "../../core/types.ts";
import { t } from "../../i18n/index.ts";
import { InlineText } from "./InlineText.tsx";
import { tripName, typedName } from "../view/trip-label.ts";

/** The default name of an untitled trip: "Untitled trip 12" ("Trip" for one with no number). */
export function untitledName(trip: Pick<Trip, "name" | "number">): string {
  return tripName({ name: null, number: trip.number }, (number) =>
    number === null ? t("trip.title") : t("trip.untitled", { number }),
  );
}

/**
 * The name of a trip in the current widget, typed in place (D6). An untitled trip shows its
 * default ("Untitled trip 12") as a placeholder: a tap gives an empty field, and a field left
 * empty keeps the trip untitled, with its number. In the record widget the name is saved when the
 * field loses the focus (`onSave`); on the trip's screen it hands what is typed to the screen
 * (`onChange`), which keeps it at Done.
 */
export function TripNameInput({
  trip,
  onChange,
  onSave,
  editable = true,
  placeholderTone = "text",
}: {
  trip: Pick<Trip, "name" | "number">;
  /** What is typed, as it is typed (the trip's screen keeps it until Done). */
  onChange?: (text: string) => void;
  /** Without `onChange`: the name to store when the field loses the focus, `null` for none. */
  onSave?: (name: string | null) => void;
  /** `false`: read only (the trip's screen until Edit is pressed). */
  editable?: boolean;
  /** The default name in black (`text`, the trip's name) or grey (`muted`, an empty field). */
  placeholderTone?: "muted" | "text";
}) {
  const placeholder = untitledName(trip);
  // The default typed as it is, or nothing, is no name: the trip keeps its number.
  const store = (text: string) => onSave?.(typedName(text, placeholder));
  return (
    <InlineText
      value={trip.name}
      placeholder={placeholder}
      label={t("details.name")}
      {...(onChange ? { onChange } : { onCommit: store })}
      look="label"
      placeholderTone={placeholderTone}
      maxLength={DETAIL_MAX.name}
      editable={editable}
      testID="trip-name"
    />
  );
}
