import { useEffect, useRef, useState } from "react";
import { Alert } from "react-native";
import { recordingHealth, type Readiness } from "../../core/liveness.ts";
import { phoneTimeZone } from "../../core/present.ts";
import type { TripRepository } from "../../core/repository.ts";
import type { Trip } from "../../core/types.ts";
import { LANGUAGE, t } from "../../i18n/index.ts";
import {
  CannotRecord,
  ensureRecording,
  pauseTrip,
  restartTrip,
  resumeTrip,
  stopTrip,
  updateTripDetails,
} from "../../native/actions.ts";
import { startWhenReady } from "../../native/start.ts";
import { useNow } from "../hooks/phone.ts";
import { useRegistered, type Check } from "../hooks/recording.ts";
import { useProgress, useTrips } from "../hooks/trips.ts";
import { announce } from "../system/announce.ts";
import { lastEndedTrip } from "../view/home.ts";
import {
  buttonsFor,
  warningOf,
  type MainButton,
  type SideButton,
  type Warning,
} from "../view/recording-view.ts";
import type { Nav } from "../view/router.ts";
import { widgetValues } from "../view/widget-values.ts";

/** What keeps the phone from recording. */
export type Blocked = Exclude<Readiness, "ready">;

/** Which button's action runs: only that one shows it. */
export type Busy = "main" | "side" | "again" | "restart" | null;

/** What the buttons of a recording do. Stop and Restart ask first. */
export interface RecordActions {
  /** Start; the screen of the permissions when something stands in the way. */
  start: () => void;
  /** Stop of the big button (`main`) or of the small one while paused (`side`). */
  stop: (which: "main" | "side") => void;
  pause: () => void;
  resume: () => void;
  /** The open trip again from now, its time and km cleared (the small Restart). */
  restartTrip: () => void;
  /** Restart recording, on the warning of a recording that seems stuck. */
  restartRecording: () => void;
  /** Stores the name typed in the widget, with the other details as they are. */
  saveName: (name: string | null) => void;
  /** Opens the screen of the widget's trip. */
  open: () => void;
}

/** The recording as the record widget and the home screen show it. */
export interface RecordState {
  /** The trip that records or is paused. */
  active: Trip | null;
  /** The trip of the widget: the open one, else the last that ended. */
  widgetTrip: Trip | null;
  /** The time without the pauses and the km of `widgetTrip`, as shown. */
  elapsed: string;
  km: string;
  main: MainButton;
  side: SideButton | null;
  busy: Busy;
  /** The one warning of a recording that matters most (`warningOf`). */
  warning: Warning | null;
  actions: RecordActions;
}

/**
 * The state and the actions of the recording (D4), for the switcher at the bottom of every screen
 * (`RecordPanel.tsx`): the trip of the widget and its count, which buttons show and which one
 * works, what goes wrong, and what each button does. Nothing is drawn here.
 *
 * After `Home` and `Recording` of `mileage-app` (`src/ui/screens/`), with Pause and Resume,
 * without the purpose of stage 2 and what talks to its server.
 */
export function useRecording({
  store,
  nav,
  check,
}: {
  store: TripRepository;
  nav: Nav;
  check: Check | null;
}): RecordState {
  const { trips, active } = useTrips(store);
  const last = lastEndedTrip(trips);
  const widgetTrip = active ?? last;
  const now = useNow(active ? 1000 : 30_000);
  const progress = useProgress(store, active?.id ?? null, active?.state ?? null);
  // The time of the last trip without its pauses, for the widget while no trip is open.
  const lastProgress = useProgress(
    store,
    active === null && last?.source === "recorded" ? last.id : null,
    last?.state ?? null,
  );
  const [busy, setBusy] = useState<Busy>(null);
  // Not asked while a button's action runs: Stop stops the updates before it ends the trip, and
  // Resume opens the segment before it starts them, so an answer in between is a false "stopped".
  // Asked again at once when the action is done.
  const registered = useRegistered(active?.state === "recording" && busy === null);
  const [actionFailed, setActionFailed] = useState(false);
  const [restartFailed, setRestartFailed] = useState(false);
  const [restartBlocked, setRestartBlocked] = useState<Blocked | null>(null);
  // A check of C5 older than this was answered here (a restart or a resume that worked).
  const [checkHandledAt, setCheckHandledAt] = useState(0);

  // Said to a screen reader: a trip that starts, a recording that stops by itself.
  const shownId = useRef<string | null>(null);
  useEffect(() => {
    const id = active?.id ?? null;
    if (id !== null && shownId.current === null) announce(t("announce.recording.started"));
    shownId.current = id;
  }, [active?.id]);
  useEffect(() => {
    if (registered === false) announce(t("announce.recording.stuck"));
  }, [registered]);
  // A new trip starts without the failures of the last one.
  useEffect(() => {
    setActionFailed(false);
    setRestartFailed(false);
    setRestartBlocked(null);
  }, [active?.id]);

  const checkBlocked =
    check?.kind === "done" && check.ensured.kind === "blocked" && check.at > checkHandledAt
      ? check.ensured.reason
      : null;
  const health = active
    ? recordingHealth({
        segmentStartedAt: active.segmentStartedAt,
        lastFixAt: progress === null ? undefined : progress.lastFixAt,
        now,
      })
    : ({ kind: "waiting" } as const);
  const warning = warningOf({
    state: active?.state ?? null,
    actionFailed,
    restartFailed,
    blocked: restartBlocked ?? checkBlocked,
    registered,
    health,
    signal: progress?.signal ?? null,
  });
  const { main, side } = buttonsFor(active?.state ?? null);

  // No clock time in the switcher: the trip's screen has it.
  const { elapsed, km } =
    widgetTrip === null
      ? { elapsed: "", km: "" }
      : widgetValues(widgetTrip, active ? progress : lastProgress, now, LANGUAGE, phoneTimeZone());

  /**
   * Runs the action of a button; only that button shows that it works (`which`), so the other one
   * keeps its size and place. A failure the driver cannot fix is said once.
   */
  const act = (
    which: Busy,
    action: () => Promise<unknown>,
    onRefusal?: (e: CannotRecord) => void,
  ) => {
    setBusy(which);
    setActionFailed(false);
    action()
      .catch((e: unknown) => {
        if (e instanceof CannotRecord && onRefusal) onRefusal(e);
        else setActionFailed(true);
      })
      .finally(() => setBusy(null));
  };

  // Stop asks first, in a dialog of the system. The details of the trip are typed afterwards on
  // its screen (D6), not at Stop: the window of D4b and its switch went after they were tried.
  const confirmStop = (which: "main" | "side", id: string) => {
    Alert.alert(t("home.stop.title"), t("home.stop.message"), [
      { text: t("common.cancel"), style: "cancel" },
      {
        text: t("home.stop"),
        style: "destructive",
        onPress: () =>
          act(which, async () => {
            await stopTrip(id);
            announce(t("announce.recording.stopped"));
          }),
      },
    ]);
  };

  // Restart asks first, as Stop: the open trip starts again from now, the same trip (its number
  // stays), its time and km so far cleared. A phone that cannot record goes to the permissions.
  const confirmRestart = (trip: Trip) => {
    Alert.alert(t("home.restart.title"), t("home.restart.message"), [
      { text: t("common.cancel"), style: "cancel" },
      {
        text: t("home.restart"),
        style: "destructive",
        onPress: () =>
          act(
            "again",
            async () => {
              await restartTrip(trip.id);
              setCheckHandledAt(Date.now());
            },
            () =>
              nav.push({
                name: "permissions",
                next: trip.state === "paused" ? "resume" : "restart",
              }),
          ),
      },
    ]);
  };

  const actions: RecordActions = {
    start: () =>
      act("main", async () => {
        // Straight to the trip when nothing stands in the way; else the screen of the
        // permissions, which shows what does.
        if ((await startWhenReady()) === null) {
          nav.push({ name: "permissions", next: "start" });
        }
      }),
    stop: (which) => {
      if (active) confirmStop(which, active.id);
    },
    pause: () => {
      if (active) act("side", () => pauseTrip(active.id));
    },
    resume: () => {
      if (!active) return;
      act(
        "main",
        async () => {
          await resumeTrip(active.id);
          setCheckHandledAt(Date.now());
        },
        () => nav.push({ name: "permissions", next: "resume" }),
      );
    },
    restartTrip: () => {
      if (active && active.state !== "ended") confirmRestart(active);
    },
    restartRecording: () => {
      setBusy("restart");
      setRestartFailed(false);
      ensureRecording({ force: true })
        .then(
          (ensured) => {
            if (ensured.kind === "blocked") {
              setRestartBlocked(ensured.reason);
            } else {
              setRestartBlocked(null);
              setCheckHandledAt(Date.now());
            }
          },
          () => setRestartFailed(true),
        )
        .finally(() => setBusy(null));
    },
    saveName: (name) => {
      if (widgetTrip === null) return;
      const { from, to, note } = widgetTrip;
      updateTripDetails(widgetTrip.id, { name, from, to, note }).catch(() => undefined);
    },
    open: () => {
      if (widgetTrip) nav.push({ name: "trip", id: widgetTrip.id });
    },
  };

  return { active, widgetTrip, elapsed, km, main, side, busy, warning, actions };
}
