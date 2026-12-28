import { encodeState, type ViewState } from "./query.ts";
import { href } from "./route.ts";

/** A saved search: filters, grouping, sort and view, per person, model and instance. */
export type Favorite = {
  id: string;
  name: string;
  view: string;
  state: ViewState;
  isDefault?: boolean;
};

/** The person signed in, whose saved searches are read and written. */
let owner = "";
export function setFavoritesOwner(user: string): void {
  owner = user;
}

const shared = (model: string) => `obop-fav:${location.origin}:${model}`;
const key = (model: string) =>
  owner ? `obop-fav:${location.origin}:${owner}:${model}` : shared(model);

const listeners = new Set<() => void>();
let changes = 0;
/** For views that list saved searches (`useSyncExternalStore`): every save counts one. */
export function subscribeFavorites(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
export const favoritesVersion = () => changes;

/** Searches saved before they had a person move, once, to the one signed in. */
function adopt(model: string): void {
  if (!owner || localStorage.getItem(key(model)) !== null) return;
  const old = localStorage.getItem(shared(model));
  if (old === null) return;
  localStorage.setItem(key(model), old);
  localStorage.removeItem(shared(model));
}

/** The saved searches of a model as links to the list. */
export function savedSearchLinks(app: string, model: string) {
  return loadFavorites(model).map((f) => ({
    key: f.id,
    name: f.name,
    href: href({ app, model, view: f.view, st: encodeState(f.state) }),
  }));
}

export function loadFavorites(model: string): Favorite[] {
  try {
    adopt(model);
    const v = JSON.parse(localStorage.getItem(key(model)) ?? "[]") as Favorite[];
    return Array.isArray(v) ? v : [];
  } catch {
    return [];
  }
}

export function saveFavorites(model: string, list: Favorite[]) {
  try {
    localStorage.setItem(key(model), JSON.stringify(list));
  } catch {
    /* storage unavailable: favorites last until reload */
  }
  changes++;
  for (const listener of listeners) listener();
}

/** Small helper for per-model view preferences (view, columns, folded columns). */
export function readPref<T>(k: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(k);
    return raw === null ? fallback : (JSON.parse(raw) as T);
  } catch {
    return fallback;
  }
}

export function writePref(k: string, v: unknown) {
  try {
    localStorage.setItem(k, JSON.stringify(v));
  } catch {
    /* ignore */
  }
}
