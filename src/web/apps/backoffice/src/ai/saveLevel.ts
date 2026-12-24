// Saving the assistant's level (`ai.autonomy_set`), in the one place that the chip of the composer
// and the slider with a Save button (AutonomyStep.tsx) share: one call at a time, a call that threw
// is a choice that was not saved like a refusal, and the page's copy of the settings follows.
import { useRef, useState } from "react";
import { followSettings, type Settings } from "../api.ts";
import { autonomySet, type Autonomy } from "./aiApi.ts";

/** The level at which the assistant changes records without asking first. */
export const FULL: Autonomy = 3;

export type LevelSaver = {
  busy: boolean;
  /** The last try was not saved; `clear` takes the word back (a new choice, a new question). */
  failed: boolean;
  clear: () => void;
  /** Save the level for everyone. Whether it was saved; false as well while a save is on its way. */
  save: (level: Autonomy) => Promise<boolean>;
};

export function useSaveLevel(token: string, onSettings?: (s: Settings) => void): LevelSaver {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const sending = useRef(false);
  async function save(level: Autonomy): Promise<boolean> {
    if (sending.current) return false;
    sending.current = true;
    setBusy(true);
    setFailed(false);
    let saved = false;
    try {
      saved = (await autonomySet(token, level)).ok;
    } catch {
      // Not saved, like a refusal.
    } finally {
      // Whatever happened, the slider is free again.
      sending.current = false;
      setBusy(false);
    }
    if (saved) void followSettings(token, onSettings);
    else setFailed(true);
    return saved;
  }
  return { busy, failed, clear: () => setFailed(false), save };
}
