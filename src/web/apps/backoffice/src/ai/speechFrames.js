// A 24 kHz mono input. Only the PCM samples leave the graph, never a speaker signal.
class SpeechFrames extends AudioWorkletProcessor {
  frame = new Int16Array(2400);
  offset = 0;
  process(inputs) {
    for (const sample of inputs[0][0] ?? []) {
      this.frame[this.offset++] = Math.round(Math.max(-1, Math.min(1, sample)) * 32767);
      if (this.offset === this.frame.length) {
        this.port.postMessage(this.frame);
        this.offset = 0;
      }
    }
    return true;
  }
}
registerProcessor("speech-frames", SpeechFrames);
