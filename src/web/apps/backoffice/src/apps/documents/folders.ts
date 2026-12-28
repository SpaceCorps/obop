// The tree of documents_folder records (parent_id) and the search that lists a folder with
// everything below it (U155): one `is` condition on folder_id naming the whole subtree.
import { compareText } from "@obop/ui";
import type { Row } from "../../api.ts";
import { decodeState, encodeState } from "../../query.ts";

export const FOLDER = "documents_folder";

export type Folders = ReadonlyMap<string, readonly Row[]>;

const name = (r: Row) => String(r.name ?? "");

/** The folders under each folder id ("" for the top), by name. */
export function childrenOf(rows: readonly Row[]): Folders {
  const known = new Set(rows.map((r) => r.id));
  const out = new Map<string, Row[]>();
  for (const r of rows) {
    const parent = typeof r.parent_id === "string" && known.has(r.parent_id) ? r.parent_id : "";
    out.set(parent, [...(out.get(parent) ?? []), r]);
  }
  for (const list of out.values()) list.sort((a, b) => compareText(name(a), name(b)));
  return out;
}

/**
 * A search that is one folder condition and nothing else, as the sidebar's tree opens: the list
 * then shows a folder, not all the documents.
 */
export function isFolderSearch(st: string): boolean {
  const [only] = decodeState(st).facets;
  return only?.op === "is" && only.f === "folder_id" && st === folderState(only.v);
}

/** `id` and every folder below it, the folder first; a folder that loops back is named once. */
export function subtree(id: string, children: Folders): string[] {
  const out = new Set([id]);
  for (const at of out) for (const c of children.get(at) ?? []) out.add(c.id);
  return [...out];
}

/** The search that lists a folder's documents and those of the folders below it. */
export const folderState = (ids: readonly string[]): string =>
  encodeState({ facets: [{ op: "is", f: "folder_id", v: [...ids] }], group: [] });

/** The folder a search is narrowed to: one folder, or a folder with everything below it. */
export function chosenFolder(st: string, children: Folders): string {
  const c = decodeState(st).facets.find((x) => x.op === "is" && x.f === "folder_id");
  if (c?.op !== "is" || !c.v[0]) return "";
  if (c.v.length === 1) return c.v[0];
  const all = new Set(subtree(c.v[0], children));
  return all.size === c.v.length && c.v.every((v) => all.has(v)) ? c.v[0] : "";
}

/**
 * The folder a search shows the whole of: its one condition names the folder and everything below
 * it. "" when something else narrows the list too, or a sub-folder is left out: an empty result
 * then does not mean the folder is empty.
 */
export function wholeFolder(st: string, children: Folders): string {
  const id = chosenFolder(st, children);
  const [only, ...more] = decodeState(st).facets;
  if (!id || more.length || only?.op !== "is") return "";
  return only.v.length === subtree(id, children).length ? id : "";
}
