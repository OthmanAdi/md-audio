export type SpeechState = {
  phase: "idle" | "loading" | "generating" | "playing" | "ready" | "stopped" | "error";
  progress: number | null;
  generated: number;
  total: number;
  wav: Blob | null;
  seconds: number;
  error: string | null;
};
export type SpeechRequest = { chunks: string[] };
export type SpeechReply =
  | { type: "progress"; fraction: number }
  | { type: "loaded" | "done" }
  | { type: "chunk"; pcm: Int16Array<ArrayBuffer> }
  | { type: "error"; message: string };

const RATE = 24000;
const initial = (): SpeechState => ({
  phase: "idle", progress: null, generated: 0, total: 0, wav: null, seconds: 0, error: null,
});

function wavFile(parts: Int16Array<ArrayBuffer>[], frames: number) {
  const header = new DataView(new ArrayBuffer(44));
  const fourCC = (at: number, text: string) => {
    for (let index = 0; index < text.length; index++) header.setUint8(at + index, text.charCodeAt(index));
  };
  fourCC(0, "RIFF");
  header.setUint32(4, 36 + frames * 2, true);
  fourCC(8, "WAVE");
  fourCC(12, "fmt ");
  header.setUint32(16, 16, true);
  header.setUint16(20, 1, true);
  header.setUint16(22, 1, true);
  header.setUint32(24, RATE, true);
  header.setUint32(28, RATE * 2, true);
  header.setUint16(32, 2, true);
  header.setUint16(34, 16, true);
  fourCC(36, "data");
  header.setUint32(40, frames * 2, true);
  return new Blob([header.buffer, ...parts], { type: "audio/wav" });
}

export class SpeechSession {
  private state = initial();
  private worker: Worker | null = null;
  private context: AudioContext | null = null;
  private nodes = new Set<AudioBufferSourceNode>();
  private pcm: Int16Array<ArrayBuffer>[] = [];
  private scheduled = 0;
  private frames = 0;
  private nextTime = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private run = 0;
  private working = false;
  private playing = false;
  private publish: (state: SpeechState) => void;

  constructor(publish: (state: SpeechState) => void) {
    this.publish = publish;
  }

  private update(patch: Partial<SpeechState>) {
    this.state = { ...this.state, ...patch };
    this.publish(this.state);
  }

  private releaseAudio() {
    clearTimeout(this.timer);
    for (const node of this.nodes) {
      node.onended = null;
      node.stop();
      node.disconnect();
    }
    this.nodes.clear();
    if (this.context) void this.context.close().catch(() => {});
    this.context = null;
    this.playing = false;
    this.nextTime = 0;
  }

  private reset() {
    this.run++;
    if (this.working) {
      this.worker?.terminate();
      this.worker = null;
    }
    this.working = false;
    this.releaseAudio();
    this.pcm = [];
    this.frames = 0;
    this.scheduled = 0;
  }

  stop() {
    const frames = this.frames;
    const parts = this.pcm;
    this.reset();
    const wav = this.state.wav ?? (frames > 0 ? wavFile(parts, frames) : null);
    const complete = wav !== null && this.state.generated === this.state.total;
    this.update({ phase: complete ? "ready" : "stopped", wav });
  }

  dispose() {
    this.reset();
    this.worker?.terminate();
    this.worker = null;
    this.state = initial();
  }

  private fail(message: string) {
    this.reset();
    this.update({ phase: "error", error: message });
  }

  async start(chunks: readonly string[], autoplay = true): Promise<void> {
    this.reset();
    const text = chunks.filter(chunk => chunk.trim());
    const run = this.run;
    this.state = initial();
    if (!text.length) {
      this.fail("This Markdown file has no text to read.");
      return;
    }
    this.update({ phase: "loading", total: text.length });
    try {
      if (autoplay) {
        this.context = new AudioContext();
        await this.context.resume();
        if (run !== this.run) return;
        this.playing = true;
      }
      this.worker ??= new Worker(new URL("./voice.worker.ts", import.meta.url), { type: "module" });
      this.working = true;
      this.worker.onerror = (event) => {
        if (run === this.run) this.fail(event.message || "The speech worker could not start.");
      };
      this.worker.onmessage = ({ data }: MessageEvent<SpeechReply>) => {
        if (run !== this.run) return;
        try { this.receive(data); }
        catch (error) { this.fail(error instanceof Error ? error.message : String(error)); }
      };
      this.worker.postMessage({ chunks: text } satisfies SpeechRequest);
    } catch (error) {
      if (run === this.run) this.fail(error instanceof Error ? error.message : String(error));
    }
  }

  private receive(message: SpeechReply) {
    switch (message.type) {
      case "progress": this.update({ progress: message.fraction }); break;
      case "loaded": this.update({ phase: "generating", progress: 1 }); break;
      case "error": this.fail(message.message); break;
      case "chunk": {
        this.frames += message.pcm.length;
        if (this.frames * 2 + 36 > 0xffffffff) throw new Error("This recording exceeds the WAV size limit.");
        this.pcm.push(message.pcm);
        if (this.playing) this.pump();
        this.update({
          phase: this.playing ? "playing" : "generating",
          generated: this.pcm.length,
          seconds: this.frames / RATE,
        });
        break;
      }
      case "done": {
        this.working = false;
        const done = !this.playing || (this.scheduled === this.pcm.length && this.nodes.size === 0);
        this.update({ phase: done ? "ready" : "playing", wav: wavFile(this.pcm, this.frames) });
        if (done) { this.pcm = []; this.releaseAudio(); }
        break;
      }
    }
  }

  private pump() {
    const ctx = this.context;
    if (!ctx) return;
    clearTimeout(this.timer);
    // Keep Web Audio's uncompressed scheduling queue small on long readings.
    while (this.scheduled < this.pcm.length && this.nextTime < ctx.currentTime + 3) {
      const samples = this.pcm[this.scheduled++];
      const buffer = ctx.createBuffer(1, samples.length, RATE);
      const channel = buffer.getChannelData(0);
      for (let i = 0; i < samples.length; i++) channel[i] = samples[i] / 32768;
      const source = ctx.createBufferSource();
      source.buffer = buffer;
      source.connect(ctx.destination);
      this.nodes.add(source);
      source.onended = () => {
        this.nodes.delete(source);
        source.disconnect();
        if (this.scheduled < this.pcm.length) this.pump();
        else if (!this.working && !this.nodes.size) {
          this.pcm = [];
          this.releaseAudio();
          this.update({ phase: "ready" });
        }
      };
      const start = Math.max(this.nextTime, ctx.currentTime + 0.015);
      source.start(start);
      this.nextTime = start + buffer.duration;
    }
    if (this.scheduled < this.pcm.length) {
      this.timer = setTimeout(() => this.pump(), Math.max(20, (this.nextTime - ctx.currentTime - 2) * 1000));
    }
  }
}
