// Browser recognition and opt-in live dictation both write only into the current draft.
import { listenLive, type LiveOptions, type LiveError } from "./live.ts";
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

/**
 * The words that came back into the box in front of what was written into it last: a message that
 * could not be sent is given back while the person is talking. Null when the box was changed some
 * other way.
 */
export function cameBack(now: string, wrote: string): string | null {
  if (!now.endsWith(wrote)) return null;
  const front = now.slice(0, now.length - wrote.length);
  // Set apart as a message before typed words is, also before the first spoken word.
  return wrote || !front ? front : `${front}\n\n`;
}

/** Why listening failed, as far as the person can do something about it. */
export type DictationError = LiveError | "not-allowed" | "audio-capture" | "network" | "other";

const errorOf = (code: string): DictationError | null => {
  if (code === "no-speech" || code === "aborted") return null;
  if (code === "not-allowed" || code === "service-not-allowed") return "not-allowed";
  return code === "audio-capture" || code === "network" ? code : "other";
};

type Listening = { r: Pick<Recognition, "stop" | "abort"> | null; live: boolean };

export function useDictation() {
  const [listening, setListening] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [finishing, setFinishing] = useState(false);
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
    setConnecting(false);
    setFinishing(false);
    setListening(false);
  }, []);

  /** Stop listening; the words already spoken still arrive. */
  const stop = useCallback(() => {
    const now = current.current;
    if (!now) return;
    if (!now.r) return abort();
    setFinishing(true);
    now.r.stop();
    setListening(false);
  }, [abort]);

  const start = useCallback(
    async (o: {
      live?: LiveOptions;
      lang: string;
      /** What is in the box already: the words go after it. */
      base: string;
      /** What the box holds now. */
      current: () => string;
      max: number;
      apply: (text: string) => void;
    }) => {
      const Recognizer = recognizer();
      if (!Recognizer && !o.live) return;
      abort();
      const mine: Listening = { r: null, live: true };
      current.current = mine;
      setError(null);
      setListening(true);
      // What the words go after, and what was written into the box last.
      let base = o.base;
      let wrote = o.base;
      const put = (spoken: string) => {
        if (!mine.live) return;
        const now = o.current();
        if (now !== wrote) {
          const front = cameBack(now, wrote);
          // The box was changed by something else: it is left as it is, and listening ends.
          if (front === null) return abort();
          base = front + base;
        }
        const { text, full } = withSpoken(base, spoken, o.max);
        wrote = text;
        o.apply(text);
        if (full) stop();
      };
      if (o.live) {
        setLocal(false);
        setConnecting(true);
        mine.r = listenLive(
          o.live,
          put,
          (why) => {
            if (current.current !== mine) return;
            current.current = null;
            setConnecting(false);
            setFinishing(false);
            setListening(false);
            if (why) setError(why);
          },
          () => setConnecting(false),
        );
        return;
      }
      if (!Recognizer) return abort();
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
          // All results so far, final and interim: an interim one is replaced by the next event.
          const spoken = Array.from(e.results, (x) => x[0]?.transcript.trim() ?? "")
            .filter(Boolean)
            .join(" ");
          put(spoken);
        };
        r.onerror = (e) => {
          const why = errorOf(e.error);
          if (mine.live && why) setError(why);
        };
        r.onend = () => {
          if (current.current !== mine) return;
          current.current = null;
          setFinishing(false);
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

  return { listening, connecting, finishing, local, error, start, stop, abort, clearError };
}
