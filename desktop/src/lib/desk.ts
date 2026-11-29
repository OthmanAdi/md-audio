import { invoke } from "@tauri-apps/api/core";
export type VoiceList = {
  default: string | null;
  voices: Record<string, { engine: string; language: string }>;
};
export type Plan = {
  documents: {
    source: string;
    chunks: number;
    warnings: string[];
    error?: string;
  }[];
};
export type Receipt = {
  status: string;
  error?: string;
  documents?: Rendered[];
  files?: Rendered[];
  first_speech_ms?: number | null;
  combined?: {
    output: string;
    status: string;
    frames?: number;
    sample_rate?: number;
  };
};
type Rendered = {
  output: string;
  status: string;
  error?: string;
  cache_hits: number;
  duration_seconds?: number;
};
export const native = "__TAURI_INTERNALS__" in window;
export async function command<T>(
  name: string,
  args: Record<string, unknown> = {},
): Promise<T> {
  if (!native) throw new Error("Open the Windows app to read local files.");
  const result = await invoke<T & { error?: string; status?: string }>(
    name,
    args,
  );
  if (result?.error && result.status === "error") throw new Error(result.error);
  return result;
}
export const filename = (path: string) => path.split(/[\\/]/).pop() || path;
export const title = (alias: string) => {
  const name = alias.split(":").pop() || alias;
  const display = name.replace(/^af_/, "");
  return display.charAt(0).toUpperCase() + display.slice(1);
};
export const samples = [
  {
    alias: "piper:lessac",
    language: "English",
    region: "US",
    file: "lessac",
    seconds: 4.04,
  },
  {
    alias: "kokoro:af_heart",
    language: "English",
    region: "US",
    file: "heart",
    seconds: 4.1,
  },
  {
    alias: "piper:kerstin",
    language: "German",
    region: "DE",
    file: "kerstin",
    seconds: 5.55,
  },
];
