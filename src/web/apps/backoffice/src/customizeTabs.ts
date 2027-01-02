/* The tabs of Customize, read by the screen (Customize.tsx, loaded on demand) and by the title of
   the browser tab (pageTitle.ts). */
import { msg } from "@obop/ui";

export const TABS = [
  { id: "theme", label: msg("Theme"), icon: "sun" },
  { id: "apps", label: msg("Apps"), icon: "grid" },
  { id: "identity", label: msg("Identity"), icon: "star" },
  { id: "modules", label: msg("Modules"), icon: "plug" },
  { id: "updates", label: msg("Updates"), icon: "arrow-up" },
  { id: "build", label: msg("Build a module"), icon: "edit" },
  { id: "security", label: msg("Security"), icon: "shield-check" },
  { id: "ai", label: msg("AI agents"), icon: "sparkle" },
  { id: "mail", label: msg("Mail"), icon: "mail" },
  { id: "about", label: msg("About"), icon: "info" },
  { id: "brand", label: msg("Brand book"), icon: "sparkle" },
  { id: "guide", label: msg("Guide"), icon: "help" },
] as const;

/**
 * The models of the platform module and where each is managed in Customize: the tab, and the
 * heading of its section there. `#/customize/user_account` (a link, the palette, a related record)
 * opens People under Security instead of falling back to the first tab (B6).
 */
export const MODEL_TABS: Record<string, { tab: (typeof TABS)[number]["id"]; heading?: string }> = {
  user_account: { tab: "security", heading: msg("People") },
  service_account: { tab: "security", heading: msg("Service accounts") },
  service_key: { tab: "security", heading: msg("Service accounts") },
  device: { tab: "security", heading: msg("Devices") },
  security_event: { tab: "security", heading: msg("Security log") },
  sso_provider: { tab: "security" },
  google_sign_in: { tab: "security" },
  module: { tab: "modules" },
  marketplace_listing: { tab: "modules" },
};
