// Voice input for the composer (D110): the browser's speech recognition (the Web Speech API) turns
// what the person says into text in the message field. obop never receives the audio. Where the
// browser can do it on the device for the language, it is asked to; else the browser's maker may get
// the sound, which the panel says while it listens. Nothing is ever sent by voice.
import { useCallback, useEffect, useRef, useState } from "react";

/** The parts of the Web Speech API that are used; TypeScript's library does not type it. */
type Recognition = {
  lang: string;
  continuous: boolean;
  interimResults: boolean;
  processLocally?: boolean;
  onresult: ((e: ResultEvent) => void) | null;
  onerror: ((e: { error: string }) => void) | null;
  onend: (() => void) | null;
  start: () => void;
  stop: () => void;
  abort: () => void;
};
type ResultEvent = {
  results: ArrayLike<ArrayLike<{ transcript: string }> & { isFinal: boolean }>;
};
type RecognitionClass = (new () => Recognition) & {
  /** Chrome 139 and later: whether a language can be recognised on the device. */
  available?: (o: { langs: string[]; processLocally: boolean }) => Promise<string>;
};

/** The browser's recogniser, or none: then there is no microphone button. */
export function recognizer(): RecognitionClass | undefined {
  const w = globalThis as {
    SpeechRecognition?: RecognitionClass;
    webkitSpeechRecognition?: RecognitionClass;
  };
  return w.SpeechRecognition ?? w.webkitSpeechRecognition;
}

const SPEECH_LANGS: Record<string, string> = {
  de: "de-DE",
  fr: "fr-FR",
  pl: "pl-PL",
  fi: "fi-FI",
  sv: "sv-SE",
  es: "es-ES",
};

/** The speech language of a UI language: for English (and the test languages) the browser's own
 * English, so that British and Indian speakers are understood as such. */
export function speechLang(ui: string, browser: string = navigator.language): string {
  return SPEECH_LANGS[ui] ?? (browser?.toLowerCase().startsWith("en") ? browser : "en-US");
}

/**
 * `base` with what was spoken after it, cut at `max` characters of the whole (code points, as the
 * server counts them), and whether it was cut.
 */
export function withSpoken(
  base: string,
  spoken: string,
  max: number,
): { text: string; full: boolean } {
  const gap = base && !/\s$/.test(base) && spoken ? " " : "";
  const room = Math.max(0, max - [...base].length - gap.length);
  const said = [...spoken];
  if (said.length <= room) return { text: base + gap + spoken, full: false };
  return { text: room ? base + gap + said.slice(0, room).join("") : base, full: true };
}

/** Why listening failed, as far as the person can do something about it. */
export type DictationError = "not-allowed" | "audio-capture" | "network" | "other";

const errorOf = (code: string): DictationError | null => {
  if (code === "no-speech" || code === "aborted") return null;
  if (code === "not-allowed" || code === "service-not-allowed") return "not-allowed";
  return code === "audio-capture" || code === "network" ? code : "other";
};

type Listening = { r: Recognition | null; live: boolean };

export function useDictation() {
  const [listening, setListening] = useState(false);
  const [local, setLocal] = useState(false);
  const [error, setError] = useState<DictationError | null>(null);
  const current = useRef<Listening | null>(null);

  /** Stop and let the rest go: what is said after this is not written. */
  const abort = useCallback(() => {
    const now = current.current;
    if (!now) return;
    current.current = null;
    now.live = false;
    now.r?.abort();
    setListening(false);
  }, []);

  /** Stop listening; the words already spoken still arrive. */
  const stop = useCallback(() => {
    const now = current.current;
    if (!now) return;
    if (!now.r) return abort();
    now.r.stop();
    setListening(false);
  }, [abort]);

  const start = useCallback(
    async (o: {
      lang: string;
      /** What is in the box already: the words go after it. */
      base: string;
      max: number;
      apply: (text: string) => void;
    }) => {
      const Recognizer = recognizer();
      if (!Recognizer) return;
      abort();
      const mine: Listening = { r: null, live: true };
      current.current = mine;
      setError(null);
      setListening(true);
      let onDevice = false;
      try {
        onDevice =
          (await Recognizer.available?.({ langs: [o.lang], processLocally: true })) === "available";
      } catch {
        /* Not said: the browser's usual way is used. */
      }
      if (!mine.live) return;
      const failed = (why: DictationError) => {
        current.current = null;
        setListening(false);
        setError(why);
      };
      try {
        const r = new Recognizer();
        r.lang = o.lang;
        r.continuous = true;
        r.interimResults = true;
        if (onDevice) r.processLocally = true;
        r.onresult = (e) => {
          if (!mine.live) return;
          // All results so far, final and interim: an interim one is replaced by the next event.
          const spoken = Array.from(e.results, (x) => x[0]?.transcript.trim() ?? "")
            .filter(Boolean)
            .join(" ");
          const { text, full } = withSpoken(o.base, spoken, o.max);
          o.apply(text);
          if (full) stop();
        };
        r.onerror = (e) => {
          const why = errorOf(e.error);
          if (mine.live && why) setError(why);
        };
        r.onend = () => {
          if (current.current !== mine) return;
          current.current = null;
          setListening(false);
        };
        mine.r = r;
        setLocal(onDevice);
        r.start();
      } catch {
        if (current.current === mine) failed("other");
      }
    },
    [abort, stop],
  );

  const clearError = useCallback(() => setError(null), []);
  useEffect(() => abort, [abort]);

  return { listening, local, error, start, stop, abort, clearError };
}
