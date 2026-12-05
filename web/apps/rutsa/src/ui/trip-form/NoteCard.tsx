import { Text, useTheme } from "@obop/ui-native";
import { View } from "react-native";
import { DETAIL_MAX } from "../../core/details.ts";
import { t } from "../../i18n/index.ts";
import { InlineText } from "../components/InlineText.tsx";
import { useSquare } from "../hooks/square.ts";
import { GROUP_INSET, GROUP_RADIUS } from "../look.ts";

/**
 * The note of a trip on its card, as on Manual add and a trip's screen: its label, then the note
 * with no placeholder, so an empty note is an empty block and a tap anywhere in it (while it can be
 * typed) puts the cursor there. At least as high as it is wide (`useSquare`); a longer note makes
 * it grow and the screen scroll.
 */
export function NoteCard({
  value,
  onChange,
  editable = true,
  error,
  resetKey,
  testID,
}: {
  /** The note, `null` for none. */
  value: string | null;
  /** A new value draws the field again with `value` (Cancel), the card staying as it is. */
  resetKey?: number;
  onChange: (text: string) => void;
  editable?: boolean;
  /** A problem said under the note. */
  error?: string;
  testID: string;
}) {
  const theme = useTheme();
  const square = useSquare();
  return (
    <View
      onLayout={square.onLayout}
      style={{
        minHeight: square.minHeight,
        gap: theme.space[1],
        paddingVertical: theme.space[3],
        paddingHorizontal: GROUP_INSET,
        backgroundColor: theme.c.surface,
        borderRadius: GROUP_RADIUS,
      }}
    >
      <Text variant="label">{t("details.note")}</Text>
      <InlineText
        key={resetKey}
        value={value}
        placeholder=""
        label={t("details.note")}
        onChange={onChange}
        look="note"
        maxLength={DETAIL_MAX.note}
        editable={editable}
        testID={testID}
      />
      {error ? (
        <Text variant="caption" tone="danger">
          {error}
        </Text>
      ) : null}
    </View>
  );
}
