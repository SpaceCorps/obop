import { InsetsProvider, Screen, Text, ThemeProvider } from "@obop/ui-native";
import { StatusBar } from "expo-status-bar";
import type { ReactNode } from "react";
import { SafeAreaProvider, useSafeAreaInsets } from "react-native-safe-area-context";
import { t } from "./src/i18n/index.ts";
import { useStore } from "./src/ui/hooks/store.ts";
import { useThemeChoice } from "./src/ui/hooks/theme-choice.ts";
import { Routes } from "./src/ui/Routes.tsx";
import { Failed } from "./src/ui/screens/Failed.tsx";

/** Hands the space of the system bars to the components of `@obop/ui-native`. */
function Insets({ children }: { children: ReactNode }) {
  const insets = useSafeAreaInsets();
  return <InsetsProvider insets={insets}>{children}</InsetsProvider>;
}

function Loading() {
  return (
    <Screen title={t("app.title")} scroll={false}>
      <Text tone="muted">{t("common.loading")}</Text>
    </Screen>
  );
}

/** The trips are opened first: Loading while they open, the screen of the failure if they cannot. */
function Root() {
  const loaded = useStore();
  if (loaded.state === "loading") return <Loading />;
  if (loaded.state === "failed") {
    return <Failed message={loaded.message} problem={loaded.problem} retry={loaded.retry} />;
  }
  return (
    <ChosenTheme>
      <Routes store={loaded.store} recoveredStaleFile={loaded.recoveredStaleFile} />
    </ChosenTheme>
  );
}

/**
 * The look of the app once the trips are open: dark, unless light is chosen (in Profile, stage 2;
 * the choice "system" is dark too for now). Loading and the screen of a failure are dark.
 */
function ChosenTheme({ children }: { children: ReactNode }) {
  const [choice] = useThemeChoice();
  // Dark unless light is chosen (stage 1 has no choice yet, so it is dark).
  const mode = choice === "light" ? "light" : "dark";
  return (
    <ThemeProvider mode={mode}>
      {children}
      <StatusBar style={mode === "dark" ? "light" : "dark"} />
    </ThemeProvider>
  );
}

export default function App() {
  return (
    <SafeAreaProvider>
      {/* Dark, as the screens once the trips are open (`ChosenTheme`): Loading and a failure too. */}
      <ThemeProvider mode="dark">
        <Insets>
          <Root />
          <StatusBar style="light" />
        </Insets>
      </ThemeProvider>
    </SafeAreaProvider>
  );
}
