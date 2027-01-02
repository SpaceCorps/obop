// Work that begins for one session (a read of the metadata and the settings after sign-in) may
// finish after the person signed out. What it read belongs to the old session and must not be
// applied to the sign-in screen that follows (K25).
import { useEffect, useRef } from "react";

export type SessionCounter = {
  /** The session now: keep it when work starts. */
  current: () => number;
  /** A sign-out: every piece of work begun before is stale. */
  next: () => void;
  /** Whether the session `at` is still the one in force. */
  live: (at: number) => boolean;
};

export function sessionCounter(): SessionCounter {
  let n = 0;
  return {
    current: () => n,
    next: () => {
      n += 1;
    },
    live: (at) => at === n,
  };
}

/** What the browser refused to store or to remove, by key: the session then lasts until reload. */
const unstored = new Map<string, string>();

/** What the session holds under `key`, "" when that is nothing. Never throws. */
export function read(key: string): string {
  try {
    return unstored.get(key) ?? sessionStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

/** Store `v` under `key` for the session; "" removes it, as a sign-out does. Never throws. */
export function write(key: string, v: string) {
  try {
    if (v) sessionStorage.setItem(key, v);
    else sessionStorage.removeItem(key);
    unstored.delete(key);
  } catch {
    unstored.set(key, v);
  }
}

/**
 * For an answer that comes late: whether the component that asked is still on the page (`here`), and
 * whether the person who asked, whose `token` it is, is still signed in. The next person is not told.
 */
export function useLateAnswer(token: string) {
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  const signedIn = () => here.current || read("obop-token") === token;
  return { here, signedIn };
}

/** Variables and attributes the theme of a signed-in instance puts on the page root. */
const THEME_ATTRIBUTES = [
  "theme",
  "density",
  "radius",
  "customAccent",
  "siteAccent",
  "palette",
] as const;

/**
 * Take off the page root what the theme of the instance put there, so the sign-in screen after a
 * sign-out looks as one after a reload (K25). The brand's accent is put back by the caller.
 */
export function clearInstanceTheme(root: HTMLElement): void {
  const props: string[] = [];
  for (let i = 0; i < root.style.length; i++) props.push(root.style.item(i));
  for (const p of props) {
    if (
      p.startsWith("--palette-") ||
      p.startsWith("--accent") ||
      p.startsWith("--on-accent") ||
      p === "--radius"
    ) {
      root.style.removeProperty(p);
    }
  }
  for (const a of THEME_ATTRIBUTES) delete root.dataset[a];
}
