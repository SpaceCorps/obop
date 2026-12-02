import type { ReactNode } from "react";
import type { TripRepository } from "../../core/repository.ts";
import { RecordWidget } from "../components/RecordWidget.tsx";
import { TripNameInput } from "../components/TripNameInput.tsx";
import type { Check } from "../hooks/recording.ts";
import type { Warning } from "../view/recording-view.ts";
import type { Nav } from "../view/router.ts";
import { ButtonsBesideWidget, ButtonsInRow, recordButtons } from "./RecordControls.tsx";
import { useRecording } from "./useRecording.ts";

export type { Blocked } from "./useRecording.ts";

/**
 * The recording (D4), for the switcher at the bottom of every screen: the record widget with its
 * buttons (`widget`), the one warning of a recording that matters most and Restart recording, which
 * the home screen shows above its totals. It lives above the screens (`ui/Routes.tsx`), so the widget is
 * the same everywhere and a button's action goes on when the screen changes. The state and the
 * actions are `useRecording`, the buttons `RecordControls.tsx`.
 */
export function useRecordPanel({
  store,
  nav,
  check,
  compact = false,
}: {
  store: TripRepository;
  nav: Nav;
  check: Check | null;
  /**
   * Only the buttons, in a row in the middle, on the screen of the open trip, which shows its name,
   * time and km.
   */
  compact?: boolean;
}): { widget: ReactNode; warning: Warning | null; restart: () => void } {
  const state = useRecording({ store, nav, check });
  const buttons = recordButtons(state);
  const { widgetTrip, actions } = state;
  const widget = compact ? (
    <ButtonsInRow {...buttons} />
  ) : (
    <RecordWidget
      trip={widgetTrip}
      elapsed={state.elapsed}
      km={state.km}
      // The name is typed in place here too; a tap elsewhere on the card opens the trip.
      nameSlot={
        widgetTrip === null ? undefined : (
          <TripNameInput trip={widgetTrip} onSave={actions.saveName} />
        )
      }
      onPress={actions.open}
      controls={<ButtonsBesideWidget {...buttons} />}
    />
  );
  return { widget, warning: state.warning, restart: actions.restartRecording };
}
