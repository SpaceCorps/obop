import { Screen, Text, useTheme } from "@obop/ui-native";
import { View } from "react-native";
import { phoneTimeZone } from "../../core/present.ts";
import type { TripRepository } from "../../core/repository.ts";
import { LANGUAGE, t, tp } from "../../i18n/index.ts";
import { useNow } from "../hooks/phone.ts";
import { useTrips } from "../hooks/trips.ts";
import { Group } from "../components/Group.tsx";
import { Icon } from "../components/icons.tsx";
import { ListRow } from "../components/ListRow.tsx";
import type { Nav } from "../view/router.ts";
import { ScreenHeader } from "../components/ScreenHeader.tsx";
import { SectionHeader } from "../components/SectionHeader.tsx";
import { tripSections, type ListWords } from "../view/trips-list.ts";
import { HEADER_BUTTON } from "../look.ts";

/**
 * The trips on this phone that ended, called History (D5), a tab of the switcher, by the day of
 * their start, newest first, each day with its number of trips and its km; each trip with its
 * name (else From → To, else its times), its km and the mark of a trip added by hand, and a tap
 * opens its screen (the arrow at its end). Each day is a header over a rounded card of its trips,
 * as the lists of iOS (`SectionHeader`, `Group`, `ListRow`). The open trip is not history yet: the home screen shows it. The round "+" of
 * the header adds a trip by hand (D7); the sort at its left and the search under it are
 * placeholders of stage 2. Reachable without location (BR-36, US-18 AC1).
 *
 * After `Trips` of `mileage-app` (`src/ui/screens/Trips.tsx`), by day, without its server.
 *
 * A plain list in the scrolling `Screen`, as there: a `SectionList` inside the `ScrollView` of
 * `Screen` would not virtualise. Several hundred trips render well enough for the prototype.
 */
export function Trips({ store, nav }: { store: TripRepository; nav: Nav }) {
  const theme = useTheme();
  const { trips, loaded } = useTrips(store);
  // Today follows the clock; a minute is close enough for the names of the days.
  const now = useNow(60_000);
  const words: ListWords = {
    today: t("day.today"),
    trips: (count) => tp("trips.count", count),
    manual: t("trips.manual"),
  };
  const sections = tripSections(trips, now, LANGUAGE, phoneTimeZone(), words);

  return (
    <Screen
      floatingHeaderHeight={HEADER_BUTTON}
      title={t("trips.title")}
      titleSlot={
        <ScreenHeader
          title={t("trips.title")}
          // A PLACEHOLDER of stage 2, as the sort of Telegram's contacts: no tap yet.
          left={{ icon: "sort", label: t("history.sort"), inactive: true, testID: "history-sort" }}
          right={{
            icon: "plus",
            label: t("home.add"),
            onPress: () => nav.push({ name: "add" }),
            look: "filled",
            testID: "history-add",
          }}
        />
      }
    >
      {/* A PLACEHOLDER of stage 2, as the search of Telegram's contacts: not typed in yet. */}
      <View
        accessible
        accessibilityLabel={t("history.search")}
        accessibilityState={{ disabled: true }}
        testID="history-search"
        style={{
          height: 40,
          borderRadius: 20,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "center",
          gap: theme.space[2],
          backgroundColor: theme.c.surface,
          borderWidth: 1,
          borderColor: theme.c.border,
        }}
      >
        <Icon name="search" color={theme.c.textMuted} size={18} />
        <Text tone="muted">{t("history.search")}</Text>
      </View>

      {loaded && sections.length === 0 ? (
        <Text tone="muted" testID="trips-empty">
          {t("trips.empty")}
        </Text>
      ) : null}
      {sections.map((section) => (
        <View key={section.key} style={{ gap: theme.space[2] }} testID={`section-${section.key}`}>
          <SectionHeader title={section.header} />
          <Group>
            {section.trips.map((line) => (
              <ListRow
                key={line.id}
                title={line.title}
                subtitle={line.subtitle ?? undefined}
                value={line.km}
                onPress={() => nav.push({ name: "trip", id: line.id })}
                testID={`trip-${line.id}`}
              />
            ))}
          </Group>
        </View>
      ))}
    </Screen>
  );
}
