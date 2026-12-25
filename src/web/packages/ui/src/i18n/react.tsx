import {
  Fragment,
  cloneElement,
  isValidElement,
  useCallback,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { LANGS, LANG_INFO, REGIONS, isPseudo, type Lang } from "./locales.ts";
import { formatNodes, parseMessage, type FormatEnv } from "./message.ts";
import {
  formatLocale,
  getDir,
  getLang,
  getRegion,
  getVersion,
  pluralOf,
  rawMessage,
  resetLanguage,
  setLanguage,
  setRegion,
  stringEnv,
  subscribe,
  personalLang,
} from "./store.ts";
import { t } from "./store.ts";
import { Icon } from "../icons.tsx";
import { Menu, Select } from "../primitives.tsx";

/**
 * Re-renders the whole tree when the language, region or currency changes, without remounting it
 * (D6): routes, open panels, dialogs and drafts keep their state. Text comes from the global `t()`,
 * which React cannot see, so the root element is cloned: its props are a new object, the root
 * renders again, and every component below it renders again because the elements it returns are
 * new. Put the provider directly around the root component (a wrapper between them that returns its
 * `children` unchanged would stop the new render).
 *
 * What stops the new render is a cache. A `memo` component renders again only when its props change,
 * so one that shows translated text calls `useI18n()` in its body (which subscribes it). A `useMemo`
 * that holds translated, sorted or formatted text keeps the old language unless `lang` (text) or
 * `locale` (collation and formats) from `useI18n()` is in its dependencies. The back office checks
 * this in `i18nDeps.test.ts`.
 */
export function I18nProvider({ children }: { children: ReactNode }) {
  useSyncExternalStore(subscribe, getVersion);
  return <Fragment>{isValidElement(children) ? cloneElement(children) : children}</Fragment>;
}

/** Language state for components that show or change it. Text itself uses the global `t()`. */
export function useI18n() {
  useSyncExternalStore(subscribe, getVersion);
  return {
    lang: getLang(),
    region: getRegion(),
    dir: getDir(),
    locale: formatLocale(),
    personal: personalLang(),
    setLanguage,
    setRegion,
    resetLanguage,
  };
}

/** How to word a message: called each time it is drawn, so it follows a language switch. */
export type Wording = () => string;

/**
 * A message kept as how to word it, not as a finished sentence (D9): a sentence made in the old
 * language stays in it after a switch, a wording is called again in the new one. Set it with a
 * function (`setError(() => t(message))`, with `message` the English text) or null; read the
 * sentence.
 */
export function useWorded(): [string | null, (w: Wording | string | null) => void] {
  useSyncExternalStore(subscribe, getVersion);
  const [w, setW] = useState<{ word: Wording } | null>(null);
  const set = useCallback((next: Wording | string | null) => {
    if (next === null) setW(null);
    else setW({ word: typeof next === "string" ? () => next : next });
  }, []);
  return [w ? w.word() : null, set];
}

/* ================= Rich text ================= */

export type RichTags = Record<string, (children: ReactNode) => ReactNode>;
type RichVars = Record<string, unknown>;

const richEnv: FormatEnv<ReactNode> = {
  plural: pluralOf,
  number: stringEnv.number,
  value: (v) => (v instanceof Date || Array.isArray(v) ? stringEnv.value(v) : (v as ReactNode)),
  text: stringEnv.text,
  join: (parts) => parts as unknown as ReactNode,
};

function flatten(x: unknown, out: (string | ReactNode)[] = []): (string | ReactNode)[] {
  if (Array.isArray(x)) for (const i of x) flatten(i, out);
  else out.push(x as ReactNode);
  return out;
}

/**
 * A message with tags, for example "Press &lt;kbd&gt;Esc&lt;/kbd&gt; to cancel", with one renderer per tag.
 * Tags and `{placeholders}` may be reordered by a translation. Never renders HTML from the string.
 */
export function rich(
  id: string,
  vars: RichVars = {},
  tags: RichTags = {},
  ctx?: string,
): ReactNode {
  const text = rawMessage(id, ctx);
  const items = flatten(formatNodes(parseMessage(text), vars, richEnv));
  type Open = { name: string; kids: ReactNode[] };
  const root: Open = { name: "", kids: [] };
  const stack: Open[] = [root];
  const top = () => stack[stack.length - 1]!;
  let key = 0;
  const push = (n: ReactNode) => top().kids.push(<Fragment key={key++}>{n}</Fragment>);
  for (const it of items) {
    if (typeof it !== "string") {
      push(it);
      continue;
    }
    for (const piece of it.split(/(<\/?[a-z][a-z0-9]*>)/)) {
      const m = /^<(\/?)([a-z][a-z0-9]*)>$/.exec(piece);
      if (!m) {
        if (piece) push(piece);
      } else if (!m[1]) stack.push({ name: m[2]!, kids: [] });
      else if (stack.length > 1 && top().name === m[2]) {
        const done = stack.pop()!;
        const wrap = tags[done.name];
        push(wrap ? wrap(done.kids) : done.kids);
      }
    }
  }
  while (stack.length > 1) {
    const done = stack.pop()!;
    push(done.kids);
  }
  return <>{root.kids}</>;
}

/* ================= Language and region pickers ================= */

/** Languages a person can pick: the seven that ship, plus a pseudo-locale while one is active. */
export function languageOptions(current: Lang): Lang[] {
  return isPseudo(current) ? [...LANGS, current] : [...LANGS];
}

/** A compact language switcher for a header: a menu of the shipped languages, each in itself. */
export function LanguageMenu({ align = "end" }: { align?: "start" | "end" }) {
  const i18n = useI18n();
  const now = LANG_INFO[i18n.lang].native;
  return (
    <Menu
      // The word that is on the button is part of its name: a person says it to press it (WCAG 2.5.3).
      ariaLabel={`${t("Language")}: ${now}`}
      align={align}
      triggerClassName="btn ghost"
      trigger={
        <>
          <Icon name="website" size={16} />
          <span>{now}</span>
        </>
      }
      items={languageOptions(i18n.lang).map((l) => ({
        label: LANG_INFO[l].native,
        icon: l === i18n.lang ? ("check" as const) : undefined,
        onSelect: () => void i18n.setLanguage(l),
      }))}
    />
  );
}

/** A labelled select for the interface language; each language is named in itself. */
export function LanguageSelect({
  value,
  onChange,
  id,
  label,
  hint,
}: {
  value: Lang;
  onChange: (l: Lang) => void;
  id?: string;
  label?: ReactNode;
  hint?: ReactNode;
}) {
  return (
    <Select
      id={id}
      label={label ?? t("Language")}
      hint={hint}
      value={value}
      onChange={(e) => onChange(e.target.value as Lang)}
    >
      {languageOptions(value).map((l) => (
        <option key={l} value={l} lang={isPseudo(l) ? "en" : l}>
          {LANG_INFO[l].native}
        </option>
      ))}
    </Select>
  );
}

/** Region (format) select: "Same as language", then each region with an example number. */
export function RegionSelect({
  value,
  onChange,
  id,
  label,
  hint,
}: {
  value: string;
  onChange: (r: string) => void;
  id?: string;
  label?: ReactNode;
  hint?: ReactNode;
}) {
  const lang = getLang();
  const names = (() => {
    try {
      return new Intl.DisplayNames([isPseudo(lang) ? "en" : lang], { type: "region" });
    } catch {
      return null;
    }
  })();
  const sample = (loc: string) =>
    new Intl.NumberFormat(loc, { minimumFractionDigits: 2 }).format(1234.5);
  return (
    <Select
      id={id}
      label={label ?? t("Region and formats")}
      hint={hint}
      value={value}
      onChange={(e) => onChange(e.target.value)}
    >
      <option value="auto">{t("Same as language")}</option>
      {REGIONS.map((r) => {
        const country = r.split("-")[1]!;
        return (
          <option key={r} value={r}>
            {names?.of(country) ?? country} ({sample(r)})
          </option>
        );
      })}
    </Select>
  );
}
