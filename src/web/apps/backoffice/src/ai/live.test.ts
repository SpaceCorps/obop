import { describe, it, expect } from "vite-plus/test";
import { SpeechGate, Transcript } from "./live.ts";
describe("Live transcription", () => {
  it("reconciles delayed finals without duplicating text", () => {
    const transcript = new Transcript();
    expect(transcript.update({ type: "delta", id: "a", text: "A" })).toBe("A");
    transcript.update({ type: "turn", id: "a" });
    transcript.update({ type: "delta", id: "b", text: " next" });
    transcript.update({ type: "final", id: "b", text: "Next." });
    expect(transcript.update({ type: "final", id: "a", text: "First." })).toBe("First. Next.");
    expect(transcript.update({ type: "delta", id: "a", text: "late" })).toBe("First. Next.");
  });
  it("skips idle time and sends the lead-in and a single end of turn", () => {
    const sent: (Int16Array | "commit")[] = [];
    const gate = new SpeechGate((chunk) => sent.push(chunk));
    const quiet = new Int16Array(2400);
    for (let i = 0; i < 60; i++) gate.push(quiet);

    expect(sent).toHaveLength(0);
    gate.push(new Int16Array(2400).fill(1000));
    expect(sent).toHaveLength(4);
    for (let i = 0; i < 60; i++) gate.push(quiet);
    gate.finish();
    expect(sent).toHaveLength(11);
    expect(sent.at(-1)).toBe("commit");
  });
});
