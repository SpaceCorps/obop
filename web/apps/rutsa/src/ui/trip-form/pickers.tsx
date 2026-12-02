import { Text } from "@obop/ui-native";
import { Pressable } from "react-native";
import { LANGUAGE, t } from "../../i18n/index.ts";
import { DetailRow } from "../components/DetailRow.tsx";
import { IosPicker, pickerInRow, pickOnAndroid } from "../components/pick.tsx";
import { formatDay } from "../../core/present.ts";

/**
 * The row Date of Manual add: on Android the dialog of the system opens on a tap of the row, on iOS
 * the compact picker stands in it. Not after today (`max`).
 */
export function DateRow({
  value,
  max,
  zone,
  otherYear,
  error,
  onPick,
}: {
  /** The day chosen, at noon in `zone`. */
  value: Date;
  max: Date;
  zone: string;
  /** The day is of another year than today: its year is said. */
  otherYear: boolean;
  error?: string;
  onPick: (date: Date) => void;
}) {
  return (
    <DetailRow
      label={t("manual.date")}
      error={error}
      {...(pickerInRow
        ? {}
        : {
            onPress: () => {
              void pickOnAndroid("date", value, max).then((date) => {
                if (date) onPick(date);
              });
            },
          })}
      testID="manual-date"
    >
      {pickerInRow ? (
        <IosPicker mode="date" value={value} maximumDate={max} onPick={onPick} />
      ) : (
        // Black: the date is given from the start (today), it is not an empty field.
        <Text>{formatDay(value.getTime(), LANGUAGE, zone, otherYear)}</Text>
      )}
    </DetailRow>
  );
}

/**
 * The start of a trip added by hand, at the bottom right of its card, chosen with the clock of the
 * system: on Android its dialog opens on a tap of the time, on iOS the compact picker stands in its
 * place.
 */
export function StartPicker({
  value,
  shown,
  onPick,
}: {
  /** The start, as the phone's clock reads it. */
  value: Date;
  /** The start as text ("08:30"). */
  shown: string;
  onPick: (date: Date) => void;
}) {
  if (pickerInRow) {
    return <IosPicker mode="time" value={value} onPick={onPick} testID="manual-start" />;
  }
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={t("manual.start")}
      hitSlop={8}
      onPress={() => {
        void pickOnAndroid("time", value).then((date) => {
          if (date) onPick(date);
        });
      }}
      testID="manual-start"
      style={({ pressed }) => ({ opacity: pressed ? 0.6 : 1 })}
    >
      <Text tone="muted">{shown}</Text>
    </Pressable>
  );
}
