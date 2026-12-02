import { InsetsProvider, useInsets } from "@obop/ui-native";
import { memo, useEffect, useMemo, useReducer, useState, type ReactNode } from "react";
import { BackHandler, LayoutAnimation, View } from "react-native";
import type { TripRepository } from "../core/repository.ts";
import { openLocationSettings, openSettings } from "../native/permissions.ts";
import { StatusBanner } from "./components/StatusBanner.tsx";
import { TabBar, TAB_BAR_ROOM } from "./components/TabBar.tsx";
import { useKeyboardShown, usePhoneStatus } from "./hooks/phone.ts";
import { useRecordingCheck } from "./hooks/recording.ts";
import { useTrips } from "./hooks/trips.ts";
import { useRecordPanel } from "./record/RecordPanel.tsx";
import { AddTrip as AddTripScreen } from "./screens/AddTrip.tsx";
import { Home } from "./screens/Home.tsx";
import { Permissions as PermissionsScreen } from "./screens/Permissions.tsx";
import { Profile as ProfileScreen } from "./screens/Profile.tsx";
import { TripDetail as TripDetailScreen } from "./screens/TripDetail.tsx";
import { Trips as TripsScreen } from "./screens/Trips.tsx";
import { backPress, current, reduce, type Nav, type Route, type Tab } from "./view/router.ts";
import { bannerShown, problemsOf, type Problem } from "./view/status.ts";

// The screens are drawn again only when what they are given changes: the record widget above them
// (`useRecordPanel`) draws `Routes` again every second while a trip records.
const AddTrip = memo(AddTripScreen);
const Permissions = memo(PermissionsScreen);
const Profile = memo(ProfileScreen);
const TripDetail = memo(TripDetailScreen);
const Trips = memo(TripsScreen);

// The problems the driver closed in the status banner: they stay closed until the next start of
// the app, and a new one shows the banner again (`ui/view/status.ts`).
const closedProblems = new Set<Problem>();

/**
 * The screens, once the trips could be opened: the three tabs of the switcher at the bottom
 * (History, Record in the middle, the home screen, D4, and Profile), the switcher holding the
 * record widget, where a trip is recorded, on all three (`useRecordPanel`), a small stack
 * (`ui/view/router.ts`) of the screens pushed over them without the switcher (a trip, Manual add, the
 * permissions), the back button of Android, the check of a recording (C5), which runs here
 * whatever screen is open, and the status banner above every screen but the one of the
 * permissions, which says the same in full. While a trip is open the home screen says what keeps
 * it from recording (with its way on), so the banner keeps only the notifications.
 */
export function Routes({
  store,
  recoveredStaleFile,
}: {
  store: TripRepository;
  recoveredStaleFile: boolean;
}) {
  const [stack, dispatch] = useReducer(reduce, [{ name: "home" }] as Route[]);
  const [tab, setTab] = useState<Tab>("record");
  // A tab is drawn once it was shown, and then kept, so coming back to it finds it as it was.
  const [opened, setOpened] = useState<ReadonlySet<Tab>>(() => new Set<Tab>(["record"]));
  const { active } = useTrips(store);
  const check = useRecordingCheck();
  const status = usePhoneStatus();
  const insets = useInsets();
  const [, setClosings] = useState(0);
  // The switcher with the record widget: every screen keeps room at its bottom as high as it is.
  const [barRoom, setBarRoom] = useState(TAB_BAR_ROOM);

  const nav: Nav = useMemo(() => {
    const show = (next: Tab) => {
      setTab(next);
      setOpened((seen) => (seen.has(next) ? seen : new Set([...seen, next])));
    };
    return {
      push: (route) => dispatch({ type: "push", route }),
      replace: (route) => dispatch({ type: "replace", route }),
      back: () => dispatch({ type: "back" }),
      home: () => dispatch({ type: "home" }),
      tab: (next) => {
        dispatch({ type: "home" });
        show(next);
      },
    };
  }, []);
  const route = current(stack);
  // On the screen of the trip being recorded the switcher keeps only its buttons: the screen shows
  // the rest.
  const onOpenTrip =
    route.name === "trip" && active !== null && active.id === route.id && active.state !== "ended";
  const recording = useRecordPanel({ store, nav, check, compact: onOpenTrip });
  const keyboard = useKeyboardShown();

  // One screen back while there is one; Profile and History go to Record; on Record the system
  // leaves the app.
  useEffect(() => {
    const subscription = BackHandler.addEventListener("hardwareBackPress", () => {
      switch (backPress(stack, tab)) {
        case "back":
          nav.back();
          return true;
        case "record":
          nav.tab("record");
          return true;
        case "leave":
          return false;
      }
    });
    return () => subscription.remove();
  }, [stack, tab, nav]);

  const all = status === null ? [] : problemsOf(status);
  const problems = active ? all.filter((p) => p === "notifications_off") : all;
  const banner = route.name !== "permissions" && bannerShown(problems, closedProblems);
  // Under the status banner the screens have no space of the status bar to keep.
  const shown = banner ? { ...insets, top: 0 } : insets;
  const closeBanner = () => {
    // The banner folds up; the screen under it takes the space back.
    LayoutAnimation.configureNext(LayoutAnimation.Presets.easeInEaseOut);
    for (const problem of problems) closedProblems.add(problem);
    setClosings((n) => n + 1);
  };

  // The screen over the tabs; `null` while a tab is shown.
  let screen: ReactNode = null;
  switch (route.name) {
    case "home":
      break;
    case "permissions":
      screen = <Permissions nav={nav} next={route.next} />;
      break;
    case "trip":
      screen = <TripDetail store={store} nav={nav} id={route.id} />;
      break;
    case "add":
      screen = <AddTrip store={store} nav={nav} />;
      break;
  }

  // Over the tabs the keyboard would lift the switcher over the field being typed: it goes while
  // the keyboard is up there (on the tabs the name in the switcher is typed with it).
  const barShown = screen === null || !keyboard;

  return (
    <View style={{ flex: 1 }}>
      {banner ? (
        <StatusBanner
          problems={problems}
          insets={insets}
          onOpenSettings={(which) =>
            void (which === "location" ? openLocationSettings() : openSettings())
          }
          onClose={closeBanner}
        />
      ) : null}
      <InsetsProvider insets={shown}>
        {/* The tabs stay mounted under the screens over them, hidden while one is open, as in a
            navigation stack: coming back to them (from a trip, or from the permissions after
            Start) finds them as they were, read and drawn, with no flash of empty values. They
            keep room at their bottom for the switcher, which lies over them. */}
        <InsetsProvider insets={{ ...shown, bottom: shown.bottom + (barShown ? barRoom : 0) }}>
          <View style={{ flex: 1, display: screen === null ? "flex" : "none" }}>
            <View style={{ flex: 1, display: tab === "record" ? "flex" : "none" }}>
              <Home
                store={store}
                nav={nav}
                recoveredStaleFile={recoveredStaleFile}
                warning={recording.warning}
                restart={recording.restart}
              />
            </View>
            {opened.has("history") ? (
              <View style={{ flex: 1, display: tab === "history" ? "flex" : "none" }}>
                <Trips store={store} nav={nav} />
              </View>
            ) : null}
            {opened.has("profile") ? (
              <View style={{ flex: 1, display: tab === "profile" ? "flex" : "none" }}>
                <Profile />
              </View>
            ) : null}
          </View>
          {screen === null ? null : <View style={{ flex: 1 }}>{screen}</View>}
        </InsetsProvider>
        {/* The switcher with the record widget over its tabs, on every screen: a tab marked on
          the tabs, none on a screen over them. */}
        {barShown ? (
          <TabBar
            tab={screen === null ? tab : null}
            onTab={nav.tab}
            bottom={shown.bottom}
            header={recording.widget}
            onRoom={(room) => setBarRoom((was) => (Math.abs(was - room) < 0.5 ? was : room))}
          />
        ) : null}
      </InsetsProvider>
    </View>
  );
}
