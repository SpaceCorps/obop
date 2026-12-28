// The keys of the back office (U114). The Keyboard shortcuts dialog and the Brand book read this
// table, and a test holds the key handlers of the list, the board and the record panel to it.
import { msg, msgx, tx } from "@obop/ui";
import { shortcut } from "./keys.ts";

/** One row: where the keys work, the keys (`mod+K` is Ctrl or the Command key), what they do. */
export type Shortcut = { where: string; keys: string[]; does: string };

/** The names of keys that a keyboard may print in the reader's language. */
const NAMED = new Set([
  msgx("key", "Esc"),
  msgx("key", "Enter"),
  msgx("key", "Space"),
  msgx("key", "Shift"),
  msgx("key", "Alt"),
  msgx("key", "Home"),
  msgx("key", "End"),
  msgx("key", "Backspace"),
]) as Set<string>;

export const keyLabel = (k: string): string =>
  k.startsWith("mod+") ? shortcut(k.slice(4)) : NAMED.has(k) ? tx("key", k) : k;

const ARROWS = ["↑", "↓", "←", "→"];

export const SHORTCUTS: Shortcut[] = [
  {
    where: msg("Everywhere"),
    keys: ["mod+K"],
    does: msg("Open the command palette: apps, records and actions in one box."),
  },
  {
    where: msg("Everywhere"),
    keys: ["mod+J"],
    does: msg("Open or close the AI assistant, where it is on."),
  },
  { where: msg("Everywhere"), keys: ["?"], does: msg("Show this list of keyboard shortcuts.") },
  {
    where: msg("Everywhere"),
    keys: ["Esc"],
    does: msg("Close the topmost menu, dialog, panel or search."),
  },
  {
    where: msg("Tabs and choices"),
    keys: ["←", "→", "Home", "End"],
    does: msg("Move between options; selection follows focus."),
  },
  {
    where: msg("Menus"),
    keys: ["↓", "↑", "Enter", "Esc"],
    does: msg("Move, choose, close and return focus to the trigger."),
  },
  {
    where: msg("Search box"),
    keys: ["Alt", "↓"],
    does: msg("Open the filter, group and favourites panel."),
  },
  {
    where: msg("Search box"),
    keys: ["Backspace"],
    does: msg("Remove the last filter when the box is empty."),
  },
  {
    where: msg("List"),
    keys: [...ARROWS, "Home", "End"],
    does: msg("Move between cells. Home and End jump to the row ends."),
  },
  {
    where: msg("List"),
    keys: ["Enter", "Space", "F2"],
    does: msg("Open the record, select the row, edit the cell."),
  },
  { where: msg("Kanban board"), keys: ARROWS, does: msg("Move between cards and columns.") },
  { where: msg("Kanban board"), keys: ["Enter"], does: msg("Open the record.") },
  {
    where: msg("Kanban board"),
    keys: ["Shift", "←", "→"],
    does: msg("Move the focused card to the next or previous column."),
  },
  { where: msg("Record panel"), keys: ["mod+S"], does: msg("Save the record.") },
  {
    where: msg("Record panel"),
    keys: ["Alt", "↑", "↓"],
    does: msg("Show the previous or next record of the list."),
  },
  {
    where: msg("Record panel"),
    keys: ["Esc"],
    does: msg("Close it (asks first if there are unsaved changes)."),
  },
];
