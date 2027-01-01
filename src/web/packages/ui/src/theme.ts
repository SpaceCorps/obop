import { accentVars, hexToOklch } from "./colors.ts";
import { PALETTES } from "./palettes.ts";
import { msg } from "./i18n/store.ts";

export { PALETTES };

export type ThemeMode = "system" | "light" | "dark";
export type ThemeDensity = "compact" | "snug" | "comfortable" | "relaxed" | "sparse";
export type ThemeRadius = keyof typeof RADII;
export type ThemeSettings = {
  accent: string;
  palette?: string;
  mode: ThemeMode;
  density: ThemeDensity;
  radius: ThemeRadius;
};

export const SITE_ACCENT = "#2c4039";
/** Preset accents offered in the theme picker. The default is the first. */
export const ACCENTS = [
  { name: msg("Neutral"), value: "#383838" },
  { name: msg("Forest"), value: SITE_ACCENT },
  { name: msg("Violet"), value: "#6d3fd0" },
  { name: msg("Indigo"), value: "#3b5bdb" },
  { name: msg("Teal"), value: "#0b8a8f" },
  { name: msg("Green"), value: "#2b8a3e" },
  { name: msg("Amber"), value: "#d9730d" },
  { name: msg("Rose"), value: "#d6336c" },
  { name: msg("Slate"), value: "#495670" },
];

export const DEFAULT_THEME: ThemeSettings = {
  palette: "",
  accent: ACCENTS[0]!.value,
  mode: "system",
  density: "comfortable",
  radius: "soft",
};

export const RADII = {
  sharp: "4px",
  slight: "8px",
  soft: "12px",
  rounded: "16px",
  round: "20px",
} as const;

/**
 * Put a theme on the document: an attribute change per axis, plus the accent's custom properties.
 * `--accent` and `--radius` are set inline so the person's choice always wins over the defaults
 * in tokens.css.
 */
export function applyTheme(t: ThemeSettings, root: HTMLElement = document.documentElement) {
  for (const [k, v] of Object.entries(accentVars(t.accent))) root.style.setProperty(k, v);
  root.style.setProperty("--accent-h", String(Math.round(hexToOklch(t.accent).h)));
  root.style.setProperty("--radius", RADII[t.radius]);

  const accent = t.accent.toLowerCase();
  const palette = PALETTES.find(
    (p) => p.name === t.palette && p.mode === t.mode && p.hex === accent,
  );
  root.toggleAttribute("data-site-accent", !palette && accent === SITE_ACCENT);
  root.toggleAttribute(
    "data-custom-accent",
    !!palette || (accent !== DEFAULT_THEME.accent && accent !== SITE_ACCENT),
  );
  if (palette) root.dataset.palette = palette.name;
  else delete root.dataset.palette;
  for (const role of [
    "card",
    "bg",
    "mist",
    "ink",
    "primary",
    "onPrimary",
    "secondary",
    "accent",
    "info",
    "success",
    "warning",
    "danger",
    "box",
    "field",
  ] as const) {
    const key = "--palette-" + role;
    // Keep the preset's exact field and card shapes only at its own slider position.
    const shape = role === "box" || role === "field";
    if (palette && (!shape || palette.radius === t.radius))
      root.style.setProperty(key, palette[role]);
    else root.style.removeProperty(key);
  }
  root.dataset.density = t.density;
  root.dataset.radius = t.radius;
  if (t.mode === "system") delete root.dataset.theme;
  else root.dataset.theme = t.mode;
}
