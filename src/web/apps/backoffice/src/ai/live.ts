import framesUrl from "./speechFrames.js?worker&url";

export type SpeechUse = "assistant" | "meeting" | "voice_chat";
export type LiveOptions = {
  token: string;
  model: string;
  usage: SpeechUse;
  shareTab?: boolean;
};
export type LiveError =
  | "not-allowed"
  | "audio-capture"
  | "connection"
  | "no-tab-audio"
  | "unsupported";
type SpeechEvent = { type: "turn" | "delta" | "final"; id: string; text?: string };

// A final replaces its partial, even if another turn has already started.
export class Transcript {
  private turns = new Map<string, string>();
  private done = new Set<string>();
  update(event: SpeechEvent) {
    const { id, type, text = "" } = event;
    if (!this.done.has(id)) {
      const previous = this.turns.get(id) ?? "";
      this.turns.set(id, type === "final" ? text : previous + text);
      if (type === "final") this.done.add(id);
    }
    return [...this.turns.values()]
      .map((part) => part.trim())
      .filter(Boolean)
      .join(" ");
  }
}

// Keep a short lead-in for quiet consonants. End on a pause or after 25 seconds
// of uninterrupted speech. A long silence costs no audio minutes.
export class SpeechGate {
  private lead: Int16Array[] = [];
  private count = 0;
  private quiet = 0;
  constructor(private send: (frame: Int16Array | "commit") => void) {}
  push(frame: Int16Array) {
    let power = 0;
    for (const sample of frame) power += sample * sample;
    const voice = power / frame.length > 150 ** 2;
    if (!this.count && !voice) {
      this.lead.push(frame);
      if (this.lead.length > 3) this.lead.shift();
      return;
    }
    for (const part of this.lead) {
      this.send(part);
      this.count++;
    }
    this.lead = [];
    this.send(frame);
    this.count++;
    this.quiet = voice ? 0 : this.quiet + 1;
    if (this.quiet >= 6 || this.count >= 250) this.finish();
  }
  finish() {
    if (this.count) {
      if (this.count === 1) this.send(new Int16Array(2400));
      this.send("commit");
    }
    this.count = this.quiet = 0;
    this.lead = [];
  }
}

export function listenLive(
  options: LiveOptions,
  write: (text: string) => void,
  end: (why?: LiveError) => void,
  ready: () => void,
) {
  const streams: MediaStream[] = [];
  const transcript = new Transcript();
  let context: AudioContext | undefined;
  let frames: AudioWorkletNode | undefined;
  let socket: WebSocket | undefined;
  let closed = false,
    stopping = false,
    connected = false;
  let pending = 0;
  let timer: number | undefined, idle: number | undefined;
  function release() {
    if (frames) frames.port.onmessage = null;
    for (const stream of streams) for (const track of stream.getTracks()) track.stop();
    void context?.close().catch(() => {});
    context = undefined;
    window.clearInterval(idle);
  }
  function close(why?: LiveError) {
    if (closed) return;
    closed = true;
    window.clearTimeout(timer);
    release();
    socket?.close();
    end(why);
  }
  const fail = () => close("connection");
  const gate = new SpeechGate((packet) => {
    if (closed) return;
    if (!socket || socket.readyState !== WebSocket.OPEN || socket.bufferedAmount > 192000)
      return fail();
    if (packet === "commit") pending++;
    socket.send(packet === "commit" ? packet : packet.slice().buffer);
  });
  function stop() {
    if (closed || stopping) return;
    stopping = true;
    release();
    gate.finish();
    if (!pending) close();
    else timer = window.setTimeout(fail, 12000);
  }
  function add(stream: MediaStream) {
    streams.push(stream);
    if (closed) {
      release();
      return false;
    }
    if (!stream.getAudioTracks().length) {
      close("no-tab-audio");
      return false;
    }
    for (const track of stream.getAudioTracks()) track.onended = stop;
    for (const track of stream.getVideoTracks()) {
      track.enabled = false;
      track.onended = stop;
    }
    return true;
  }
  async function begin() {
    const devices = navigator.mediaDevices;
    if (
      !devices?.getUserMedia ||
      !globalThis.AudioWorkletNode ||
      !globalThis.AudioContext ||
      (options.shareTab && !devices.getDisplayMedia)
    )
      return close("unsupported");
    context = new AudioContext({ sampleRate: 24000 });
    const resumed = context.resume().catch(fail);
    if (options.shareTab && !add(await devices.getDisplayMedia({ video: true, audio: true })))
      return;
    if (
      !add(
        await devices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true } }),
      )
    )
      return;
    await resumed;
    if (closed || !context) return;
    await context.audioWorklet.addModule(framesUrl);
    if (closed || !context) return;
    frames = new AudioWorkletNode(context, "speech-frames", {
      channelCount: 1,
      channelCountMode: "explicit",
    });
    for (const stream of streams) context.createMediaStreamSource(stream).connect(frames);
    frames.connect(context.destination);
    const url = new URL("/api/ai/transcription/live", location.href);
    url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(url);
    socket = ws;
    timer = window.setTimeout(fail, 18000);
    ws.onopen = () =>
      ws.send(JSON.stringify({ token: options.token, model: options.model, usage: options.usage }));
    ws.onerror = ws.onclose = fail;
    ws.onmessage = (e) => {
      if (closed) return;
      const event = JSON.parse(String(e.data)) as
        | SpeechEvent
        | { type: "ready" }
        | { type: "error" };
      if (event.type === "error") return fail();
      if (event.type === "ready") {
        if (connected || !frames || stopping) return;
        connected = true;
        window.clearTimeout(timer);
        frames.port.onmessage = (msg: MessageEvent<Int16Array>) => {
          if (!closed && !stopping) gate.push(msg.data);
        };
        idle = window.setInterval(() => {
          if (ws.readyState === WebSocket.OPEN) ws.send("idle");
        }, 15000);
        ready();
        return;
      }
      if (event.type === "final") pending--;
      write(transcript.update(event));
      if (stopping && !pending) close();
    };
  }
  void begin().catch((e: unknown) => {
    const name = e instanceof DOMException ? e.name : "";
    close(
      name === "NotAllowedError"
        ? "not-allowed"
        : name === "NotFoundError" || name === "NotReadableError"
          ? "audio-capture"
          : "connection",
    );
  });
  return { stop, abort: () => close() };
}
