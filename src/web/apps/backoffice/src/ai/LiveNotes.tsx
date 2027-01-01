import { useEffect, useRef, useState } from "react";
import { Button, Select, t } from "@obop/ui";
import type { AiStatus } from "./aiApi.ts";
import { listenLive, type LiveError, type SpeechUse } from "./live.ts";

export function liveError(why: LiveError) {
  switch (why) {
    case "unsupported":
      return t("Use a browser with microphone support on a secure connection.");
    case "no-tab-audio":
      return t("Select the meeting tab and turn on tab audio.");
    case "audio-capture":
      return t("Check that your microphone is connected and available.");
    case "not-allowed":
      return t("Allow microphone access for this site and try again.");
    case "connection":
      return t("Live transcription stopped. Check the connection and the transcription service.");
  }
}

export function LiveNotes({
  token,
  status,
  disabled,
  onActive,
}: {
  token: string;
  status: AiStatus;
  disabled: boolean;
  onActive: (active: boolean) => void;
}) {
  const models = status.transcription;
  const uses = (["meeting", "voice_chat"] as const).filter(
    (use) => models?.[use] && models[use] !== "off",
  );
  const [usage, setUsage] = useState<SpeechUse>(uses[0] ?? "meeting");
  const [share, setShare] = useState(false);
  const [phase, setPhase] = useState<"idle" | "connecting" | "listening" | "finishing">("idle");
  const [error, setError] = useState<LiveError>();
  const [notes, setNotes] = useState("");
  const record = useRef<ReturnType<typeof listenLive> | null>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const model = models?.[usage];
  const active = phase !== "idle";
  useEffect(() => {
    return () => {
      record.current?.abort();
    };
  }, [token, model, disabled]);
  useEffect(() => {
    if (active && area.current) area.current.scrollTop = area.current.scrollHeight;
  }, [notes, active]);
  if (!uses.length) return null;
  function toggle() {
    if (record.current) {
      setPhase("finishing");
      record.current.stop();
      return;
    }
    if (!model) return;
    const prefix = notes ? notes + "\n" : "";
    setError(undefined);
    setPhase("connecting");
    onActive(true);
    record.current = listenLive(
      { token, model, usage, shareTab: share },
      (text) => setNotes(prefix + text),
      (why) => {
        record.current = null;
        setPhase("idle");
        setError(why);
        onActive(false);
      },
      () => setPhase("listening"),
    );
  }
  return (
    <details
      className="ai-live"
      onToggle={(e) => {
        if (!e.currentTarget.open) record.current?.stop();
      }}
    >
      <summary>
        {t("Live transcript")}
        {active && " · " + t("In progress")}
      </summary>
      <div className="ai-live-row">
        <Select
          label={t("Conversation type")}
          value={usage}
          disabled={active}
          onChange={(e) => setUsage(e.target.value as SpeechUse)}
        >
          {uses.map((use) => (
            <option key={use} value={use}>
              {use === "meeting" ? t("Meeting") : t("Voice chat")}
            </option>
          ))}
        </Select>
        <label>
          <input
            type="checkbox"
            checked={share}
            disabled={active}
            onChange={(e) => setShare(e.target.checked)}
          />{" "}
          {t("Include tab audio")}
        </label>
      </div>
      <p className="hint">
        {t(
          "Get everyone’s permission first. Audio goes to the transcription service. Copy your notes before closing this chat.",
        )}{" "}
        {model}
      </p>
      <textarea
        ref={area}
        rows={4}
        aria-label={t("Transcript")}
        value={notes}
        readOnly={active}
        onChange={(e) => setNotes(e.target.value)}
      />
      <div className="ai-live-row">
        <Button
          disabled={
            disabled ||
            phase === "finishing" ||
            !model ||
            !status.transcription_models?.includes(model)
          }
          onClick={toggle}
        >
          {active ? t("Stop") : t("Start transcription")}
        </Button>
        <Button
          variant="ghost"
          disabled={!notes}
          onClick={() => {
            area.current?.select();
            void navigator.clipboard?.writeText(notes).catch(() => {});
          }}
        >
          {t("Copy")}
        </Button>
        <span role="status" className="hint">
          {phase === "connecting"
            ? t("Connecting…")
            : phase === "listening"
              ? t("Listening…")
              : phase === "finishing"
                ? t("Finishing…")
                : ""}
        </span>
      </div>
      {error && <div role="alert">{liveError(error)}</div>}
    </details>
  );
}
