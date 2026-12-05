import { useTheme } from "@obop/ui-native";
import type { ReactNode } from "react";
import { View } from "react-native";
import { t } from "../../i18n/index.ts";
import { RoundButton } from "../components/RoundButton.tsx";
import { RoundIconButton } from "../components/RoundIconButton.tsx";
import { ROUND_ICON_SIZE, ROUND_SIZE } from "../look.ts";
import type { RecordState } from "./useRecording.ts";

/** The buttons of a recording, drawn: the big one, the small one beside it, and Restart. */
export interface RecordButtons {
  main: ReactNode;
  /** Pause, or Stop while paused; `null` without an open trip. */
  side: ReactNode | null;
  /** Restart of the open trip; `null` without one. */
  again: ReactNode | null;
}

/**
 * The buttons of the recording's state: the big round one goes Start, then Stop with Pause and
 * Restart, then Resume with Stop and Restart while paused.
 */
export function recordButtons(state: RecordState): RecordButtons {
  const { active, busy, actions } = state;
  const main = (() => {
    switch (state.main) {
      case "start":
        return (
          <RoundButton
            label={t("home.start")}
            shape="circle"
            hint={t("home.start.hint")}
            busy={busy === "main"}
            onPress={actions.start}
            testID="start"
          />
        );
      case "stop":
        return (
          <RoundButton
            label={t("home.stop")}
            shape="square"
            hint={t("home.stop.hint")}
            busy={busy === "main"}
            onPress={() => actions.stop("main")}
            testID="stop"
          />
        );
      case "resume":
        return (
          <RoundButton
            label={t("home.resume")}
            shape="circle"
            busy={busy === "main"}
            onPress={actions.resume}
            testID="resume"
          />
        );
    }
  })();

  const side =
    state.side === null || !active ? null : state.side === "pause" ? (
      <RoundIconButton
        icon="pause"
        label={t("home.pause")}
        busy={busy === "side"}
        onPress={actions.pause}
        testID="pause"
      />
    ) : (
      <RoundIconButton
        icon="stop"
        label={t("home.stop")}
        danger
        busy={busy === "side"}
        onPress={() => actions.stop("side")}
        testID="stop-paused"
      />
    );

  const again =
    active && active.state !== "ended" ? (
      <RoundIconButton
        icon="restart"
        label={t("home.restart")}
        busy={busy === "again"}
        onPress={actions.restartTrip}
        testID="restart-trip"
      />
    ) : null;

  return { main, side, again };
}

/**
 * The buttons alone, in a row in the middle: the round one, Restart at its left and Pause (Stop
 * while paused) at its right; on the screen of the open trip, which shows its name, time and km.
 */
export function ButtonsInRow({ main, side, again }: RecordButtons) {
  const theme = useTheme();
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        gap: theme.space[5],
      }}
      testID="current-buttons"
    >
      {again ?? <View style={{ width: ROUND_ICON_SIZE }} />}
      {main}
      {side ?? <View style={{ width: ROUND_ICON_SIZE }} />}
    </View>
  );
}

/**
 * The buttons at the right of the record widget: Pause (Stop while paused) over Restart, small and
 * round, as high as the round button together, at its left; with no trip open there are none and
 * the round button stands in the middle of the place, which keeps its width, so the three at its
 * left do not move. As far from the right edge of the switcher as the round button is from its
 * top edge and from the tabs (`components/TabBar.tsx`).
 */
export function ButtonsBesideWidget({ main, side, again }: RecordButtons) {
  const theme = useTheme();
  return (
    <View
      style={{
        width: ROUND_ICON_SIZE + theme.space[2] + ROUND_SIZE,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: again === null ? "center" : "flex-start",
        gap: theme.space[2],
        marginRight: theme.space[5] - 1,
      }}
    >
      {again === null ? null : (
        <View style={{ width: ROUND_ICON_SIZE, gap: theme.space[2] }}>
          {side ?? <View style={{ height: ROUND_ICON_SIZE }} />}
          {again}
        </View>
      )}
      {main}
    </View>
  );
}
