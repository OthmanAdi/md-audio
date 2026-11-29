import { AutoTokenizer, StyleTextToSpeech2Model, env } from "@huggingface/transformers";
import { KokoroTTS } from "kokoro-js";
import wasmUrl from "../node_modules/onnxruntime-web/dist/ort-wasm-simd-threaded.jsep.wasm?url";
import glueUrl from "../node_modules/onnxruntime-web/dist/ort-wasm-simd-threaded.jsep.mjs?url";
import type { SpeechReply, SpeechRequest } from "./speech";

const MODEL_ID = "onnx-community/Kokoro-82M-v1.0-ONNX";
const REVISION = "1939ad2a8e416c0acfeecc08a694d14ef25f2231";
env.allowLocalModels = false;
const wasm = env.backends.onnx.wasm;
if (wasm) {
  wasm.numThreads = 1;
  wasm.proxy = false;
  wasm.wasmPaths = {
    wasm: new URL(wasmUrl, self.location.href).href,
    mjs: new URL(glueUrl, self.location.href).href,
  };
}

let heart: KokoroTTS | undefined;

function reply(message: SpeechReply, transfer: Transferable[] = []) {
  (self as unknown as Worker).postMessage(message, transfer);
}

self.onmessage = async ({ data }: MessageEvent<SpeechRequest>) => {
  try {
    if (!heart) {
      const [model, tokenizer] = await Promise.all([
        StyleTextToSpeech2Model.from_pretrained(MODEL_ID, {
          dtype: "q8",
          device: "wasm",
          revision: REVISION,
          progress_callback: (event) => {
            if (event.status === "progress" && event.file.endsWith(".onnx") && event.total > 0) {
              reply({ type: "progress", fraction: Math.min(1, event.loaded / event.total) });
            }
          },
        }),
        AutoTokenizer.from_pretrained(MODEL_ID, { revision: REVISION }),
      ]);
      heart = new KokoroTTS(model, tokenizer);
    }
    reply({ type: "loaded" });
    for (const text of data.chunks) {
      const output = await heart.generate(text, { voice: "af_heart" });
      if (!output.audio.length || output.sampling_rate !== 24000) {
        throw new Error("Heart returned an invalid audio chunk.");
      }
      const pcm = new Int16Array(output.audio.length);
      for (let i = 0; i < pcm.length; i++) {
        const value = Math.max(-1, Math.min(1, output.audio[i]));
        pcm[i] = Math.round(value * (value < 0 ? 32768 : 32767));
      }
      reply({ type: "chunk", pcm }, [pcm.buffer]);
    }
    reply({ type: "done" });
  } catch (error) {
    reply({ type: "error", message: error instanceof Error ? error.message : String(error) });
  }
};
