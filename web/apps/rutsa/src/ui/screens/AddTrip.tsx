import { Banner, Screen, Text, useTheme, useWords } from "@obop/ui-native";
import { useState } from "react";
import { Alert, View } from "react-native";
import { DETAIL_MAX } from "../../core/details.ts";
import {
  FAST_KMH,
  checkManual,
  durationFromParts,
  parseDuration,
  type ManualField,
  type ManualForm,
} from "../../core/manual.ts";
import { dayKey, formatClock, momentOf, phoneTimeZone } from "../../core/present.ts";
import type { TripRepository } from "../../core/repository.ts";
import { LANGUAGE, t } from "../../i18n/index.ts";
import { addManualTrip } from "../../native/actions.ts";
import { CurrentWidget } from "../components/CurrentWidget.tsx";
import { DetailRow } from "../components/DetailRow.tsx";
import { Group } from "../components/Group.tsx";
import { InlineText } from "../components/InlineText.tsx";
import { ScreenHeader } from "../components/ScreenHeader.tsx";
import { useTrips } from "../hooks/trips.ts";
import { GROUP_INSET, HEADER_BUTTON } from "../look.ts";
import { DurationInput, KmInput, type DurationParts } from "../trip-form/DurationInput.tsx";
import { NoteCard } from "../trip-form/NoteCard.tsx";
import { DateRow, StartPicker } from "../trip-form/pickers.tsx";
import { PlaceRow } from "../trip-form/PlaceRow.tsx";
import { clockOf, problemText } from "../view/manual-text.ts";
import { formatElapsed } from "../view/recording-view.ts";
import type { Nav } from "../view/router.ts";
import { tripTimes } from "../view/trip-view.ts";

/**
 * A trip added by hand (D7, BR-28), in the look of a trip's screen. Under the header "Manual add"
 * the current widget of the trip being typed, state New: its name and its km typed in place, the
 * big time is how long it took, its hours, minutes and seconds typed in place (each empty part is
 * 0, shown as a grey "00"), and the time at the bottom right is when it started, chosen with the
 * clock of the system on a tap. The start is at first the moment the screen was opened. Under it
 * From and To typed in place; then Date (a picker) and Time, the start and the end that follows
 * from the duration (`08:30–09:15`, an end on another day with that day in brackets, as on a
 * trip's screen); then Note, at least as high as it is wide; Back and Save are the round buttons
 * of the header. Save checks it all (`checkManual`): each problem is said under its place, and an
 * average speed over `FAST_KMH` asks first. The trip is stored as manual and the screen goes back.
 * Reachable without location (US-18 AC1). Its parts are in `ui/trip-form/`.
 */
export function AddTrip({ store, nav }: { store: TripRepository; nav: Nav }) {
  const theme = useTheme();
  const shared = useWords();
  const { trips } = useTrips(store);
  const zone = phoneTimeZone();
  const [form, setForm] = useState<ManualForm>(() => {
    // The moment Add trip was pressed: the start until another is chosen.
    const opened = Date.now();
    return {
      name: "",
      date: dayKey(opened, zone),
      start: formatClock(opened, "en-GB", zone),
      // Made of `parts` below.
      duration: "",
      km: "",
      from: "",
      to: "",
      note: "",
    };
  });
  // Problems are said once Save was pressed, and from then on as the driver types.
  const [tried, setTried] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);
  // The hours, minutes and seconds of the duration as typed; an empty part is 0.
  const [parts, setParts] = useState<DurationParts>({ hours: "", minutes: "", seconds: "" });

  const now = Date.now();
  const duration = durationFromParts(parts.hours, parts.minutes, parts.seconds);
  const result = checkManual({ ...form, duration }, now, zone, trips);
  const set = (field: ManualField) => (text: string) => setForm((f) => ({ ...f, [field]: text }));
  const problem = (field: ManualField): string | undefined => {
    const found = result.problems[field];
    return tried && found ? problemText(found, field) : undefined;
  };

  const start = clockOf(form.start) ?? { hour: 12, minute: 0 };
  const seconds = parseDuration(duration) ?? 0;
  /** What the pickers open on, as the phone's clock reads them. */
  const values = {
    date: new Date(momentOf(form.date, 12, 0, zone)),
    start: new Date(momentOf(form.date, start.hour, start.minute, zone)),
  };

  const save = () => {
    setTried(true);
    const trip = result.trip;
    if (trip === null) return;
    const keep = () => {
      setSaving(true);
      setFailed(false);
      addManualTrip(trip).then(
        () => nav.back(),
        () => {
          setSaving(false);
          setFailed(true);
        },
      );
    };
    if (result.speedKmh !== null && result.speedKmh > FAST_KMH) {
      Alert.alert(
        t("manual.fast.title"),
        t("manual.fast.message", { speed: Math.round(result.speedKmh) }),
        [
          { text: t("common.cancel"), style: "cancel" },
          { text: t("manual.fast.save"), onPress: keep },
        ],
      );
      return;
    }
    keep();
  };

  // The number the trip gets when it is saved without a name, as the store gives it.
  const number = Math.max(0, ...trips.map((trip) => trip.number ?? 0)) + 1;
  const times =
    result.times === null
      ? form.start
      : // As on a trip's screen: an end on another day says that day in brackets.
        tripTimes(result.times, LANGUAGE, zone);
  // A duration that cannot be (minutes over 59) or none at all is said under the widget, where it
  // is typed; an end after now under Time.
  const endFuture = result.problems.duration === "end_future";
  const widgetProblem =
    problem("km") ?? (endFuture ? undefined : problem("duration")) ?? problem("name");

  return (
    <Screen
      floatingHeaderHeight={HEADER_BUTTON}
      title={t("manual.title")}
      // Back at the left (nothing is saved), Save at the right, filled: the action of the screen.
      titleSlot={
        <ScreenHeader
          title={t("manual.title")}
          left={{
            icon: "back",
            label: shared.back,
            onPress: nav.back,
            disabled: saving,
            testID: "manual-back",
          }}
          right={{
            icon: "check",
            label: t("common.save"),
            onPress: save,
            look: "filled",
            busy: saving,
            testID: "manual-save",
          }}
        />
      }
    >
      {failed ? <Banner tone="danger" title={t("manual.failed")} testID="manual-failed" /> : null}

      {/* The card of the trip, as on a trip's screen: the name and the km typed in place, the
        duration and the start chosen with a tap. */}
      <View style={{ gap: theme.space[1] }}>
        <CurrentWidget
          trip={{ state: "new", name: null, number }}
          elapsed={formatElapsed(seconds * 1000)}
          km=""
          clock={form.start}
          nameSlot={
            <InlineText
              value={form.name === "" ? null : form.name}
              placeholder={t("trip.untitled", { number })}
              label={t("details.name")}
              onChange={set("name")}
              look="label"
              // Not named yet: grey, as every field not given on this screen.
              placeholderTone="muted"
              maxLength={DETAIL_MAX.name}
              testID="manual-name-input"
            />
          }
          elapsedSlot={
            <DurationInput
              parts={parts}
              onChange={(part, text) => setParts((p) => ({ ...p, [part]: text }))}
            />
          }
          kmSlot={<KmInput value={form.km} onChange={set("km")} />}
          clockSlot={
            <StartPicker
              value={values.start}
              shown={form.start}
              onPick={(date) => set("start")(formatClock(date.getTime(), "en-GB", zone))}
            />
          }
        />
        {widgetProblem ? (
          <View style={{ paddingHorizontal: GROUP_INSET }}>
            <Text variant="caption" tone="danger" testID="manual-widget-problem">
              {widgetProblem}
            </Text>
          </View>
        ) : null}
      </View>

      <Group>
        {(["from", "to"] as const).map((field) => (
          <PlaceRow
            key={field}
            field={field}
            value={form[field] === "" ? null : form[field]}
            onChange={set(field)}
            error={problem(field)}
            testID={`manual-${field}`}
            inputTestID={`manual-${field}-input`}
          />
        ))}
      </Group>

      <Group>
        <DateRow
          value={values.date}
          max={new Date(now)}
          zone={zone}
          otherYear={form.date.slice(0, 4) !== dayKey(now, zone).slice(0, 4)}
          error={problem("date")}
          onPick={(date) => set("date")(dayKey(date.getTime(), zone))}
        />
        <DetailRow
          label={t("trip.time")}
          error={problem("start") ?? (endFuture ? problem("duration") : undefined)}
          testID="manual-time"
        >
          <Text tone="muted">{times}</Text>
        </DetailRow>
      </Group>

      <NoteCard
        value={form.note === "" ? null : form.note}
        onChange={set("note")}
        error={problem("note")}
        testID="manual-note"
      />
    </Screen>
  );
}
