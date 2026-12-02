import { Text, useTheme } from "@obop/ui-native";
import { ActivityIndicator, Pressable } from "react-native";
import { t } from "../../i18n/index.ts";
import { Icon } from "../components/icons.tsx";
import { DELETE_RED, GROUP_INSET } from "../look.ts";

/**
 * Delete trip under the note of a trip that ended, while it is edited: a bin and the words in a
 * softer red than that of recording (thin words on the dark ground look redder than the square of
 * Stop on its grey disc), on the background; a spinner while it deletes.
 */
export function DeleteTripButton({ busy, onPress }: { busy: boolean; onPress: () => void }) {
  const theme = useTheme();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={t("trip.delete")}
      accessibilityState={{ busy }}
      disabled={busy}
      onPress={onPress}
      hitSlop={8}
      testID="trip-delete"
      style={({ pressed }) => ({
        flexDirection: "row",
        alignItems: "center",
        alignSelf: "flex-start",
        gap: theme.space[3],
        paddingHorizontal: GROUP_INSET,
        paddingVertical: theme.space[2],
        opacity: pressed ? 0.6 : 1,
      })}
    >
      {busy ? (
        <ActivityIndicator size="small" color={DELETE_RED} />
      ) : (
        <Icon name="trash" color={DELETE_RED} size={20} />
      )}
      <Text variant="label" color={DELETE_RED}>
        {t("trip.delete")}
      </Text>
    </Pressable>
  );
}
