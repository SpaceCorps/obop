import { useTheme } from "@obop/ui-native";
import { Children, Fragment, type ReactNode } from "react";
import { View } from "react-native";
import { GROUP_INSET, GROUP_LINE, GROUP_RADIUS } from "../look.ts";

/**
 * A group of rows on a rounded card, as the grouped lists of iOS: no line round it, and between two
 * rows a thin line that keeps the padding of the rows at both ends (it does not reach the edges).
 * Rows left out (`null`) take no line.
 */
export function Group({ children, testID }: { children: ReactNode; testID?: string }) {
  const theme = useTheme();
  const rows = Children.toArray(children);
  return (
    <View
      testID={testID}
      style={{
        borderRadius: GROUP_RADIUS,
        overflow: "hidden",
        backgroundColor: theme.c.surface,
      }}
    >
      {rows.map((row, i) => (
        <Fragment key={i}>
          {i > 0 ? (
            <View
              style={{
                height: GROUP_LINE,
                marginHorizontal: GROUP_INSET,
                backgroundColor: theme.c.border,
              }}
            />
          ) : null}
          {row}
        </Fragment>
      ))}
    </View>
  );
}
