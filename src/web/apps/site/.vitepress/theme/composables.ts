import { computed } from "vue";
import { useData } from "vitepress";
import { messages, type Locale, type Messages } from "../../i18n/index.ts";
import translated from "../../.generated/translated.json";

export const GITHUB = "https://github.com/SpaceCorps/obop";

/** Locale, strings and link helper for the current page. Works during static rendering. */
export function useSite() {
  const { frontmatter, page, theme } = useData<{ signUp: boolean }>();
  const fm = computed(() => frontmatter.value as Record<string, any>);
  const locale = computed<Locale>(() => (fm.value["locale"] as Locale | undefined) ?? "en");
  const m = computed<Messages>(() => messages[locale.value]);
  const prefix = computed(() => (locale.value === "en" ? "" : `/${locale.value}`));
  const md = computed(() => {
    const mdUrl = fm.value["mdUrl"] as string | undefined;
    if (!mdUrl) return undefined;
    if (fm.value["fallback"] !== true) return mdUrl;
    const p = fm.value["pagePath"] as string;
    return `${p === "/" ? "/index" : p.slice(0, -1)}.md`;
  });
  // A page that is not translated is linked at its English address (see assemble.ts, localize).
  const href = (p: string) => {
    if (!p.startsWith("/") || /^\/(app|community|status)(\/|$)/.test(p)) return p;
    const own = (translated as Record<string, string[]>)[locale.value] ?? [];
    return own.includes(p.split(/[#?]/)[0]!) ? `${prefix.value}${p}` : p;
  };
  /** There is a sign-up app at /app/ to lead to (scripts/lib/paths.ts). */
  const signUp = computed(() => theme.value.signUp);
  return { fm, page, locale, m, prefix, href, md, signUp };
}
