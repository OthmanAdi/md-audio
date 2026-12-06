import { useEffect, useRef, useState } from "react";
import type { CSSProperties, DragEvent } from "react";
import {
  ArrowDownToLine,
  ArrowUpRight,
  AudioLines,
  Check,
  FileText,
  FolderOpen,
  GitFork,
  LoaderCircle,
  Play,
  Square,
  Volume2,
  X,
} from "lucide-react";
import { parseMarkdown } from "./markdown";
import { SpeechSession, type SpeechState } from "./speech";
import "./styles.css";

const repo = "https://github.com/OthmanAdi/md-audio";
const example = `# The night train

At midnight, the last train carried one passenger and a blue bicycle.

## The request stop

The station clock ticked once. She folded the map and listened for her stop.

“Here,” she said, and pressed the bell.`;
const sample = new URL("../../samples/heart.wav", import.meta.url).href;
// RMS amplitudes from the bundled Heart sample, normalized across 86 equal time windows.
const signature = [
  8, 57, 23, 64, 99, 65, 5, 92, 77, 52, 50, 26, 1, 0, 0, 0, 10, 69, 43, 66, 73,
  59, 43, 38, 43, 16, 25, 52, 54, 50, 51, 49, 23, 11, 23, 42, 43, 47, 33, 19,
  23, 60, 61, 71, 38, 19, 26, 56, 26, 41, 29, 44, 32, 26, 23, 22, 20, 12, 0, 1,
  1, 0, 0, 0, 24, 84, 98, 41, 16, 46, 83, 68, 43, 24, 66, 44, 43, 32, 34, 18, 6,
  16, 14, 8, 1, 0,
];
const idle: SpeechState = {
  phase: "idle",
  progress: null,
  generated: 0,
  total: 0,
  wav: null,
  seconds: 0,
  error: null,
};
const demo = {
  name: "night-train.md",
  source: example,
  narration: parseMarkdown(example),
  builtIn: true,
};
const time = (seconds: number) =>
  Math.floor(seconds / 60) +
  ":" +
  String(Math.floor(seconds % 60)).padStart(2, "0");

function Logo() {
  return (
    <span className="logo">
      <span className="logo-mark" aria-hidden="true">
        <i />
        <i />
        <i />
        <i />
      </span>
      md-audio
    </span>
  );
}

export default function App() {
  const [doc, setDoc] = useState(demo);
  const [view, setView] = useState<"source" | "narration">("source");
  const [state, setState] = useState<SpeechState>(idle);
  const [notice, setNotice] = useState("");
  const [drag, setDrag] = useState(false);
  const [opening, setOpening] = useState(false);
  const [samplePlaying, setSamplePlaying] = useState(false);
  const [replaying, setReplaying] = useState(false);
  const [wavUrl, setWavUrl] = useState("");
  const openInput = useRef<HTMLInputElement>(null);
  const session = useRef<SpeechSession | null>(null);
  const clip = useRef<HTMLAudioElement>(null);
  const replay = useRef<HTMLAudioElement>(null);
  const fileSerial = useRef(0);
  const dragDepth = useRef(0);
  const busy = ["loading", "generating", "playing"].includes(state.phase);
  const active = busy || replaying;
  const partial =
    state.phase === "stopped" &&
    Boolean(state.wav) &&
    state.generated < state.total;

  useEffect(() => {
    const engine = new SpeechSession(setState);
    session.current = engine;
    return () => {
      session.current = null;
      engine.dispose();
    };
  }, []);
  useEffect(() => {
    if (!state.wav) {
      setWavUrl("");
      return;
    }
    const url = URL.createObjectURL(state.wav);
    setWavUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [state.wav]);
  function stopSample() {
    if (clip.current) {
      clip.current.pause();
      clip.current.currentTime = 0;
    }
    setSamplePlaying(false);
  }
  function stop() {
    session.current?.stop();
    replay.current?.pause();
    if (replay.current) replay.current.currentTime = 0;
    setReplaying(false);
    stopSample();
  }
  async function openFile(file: File) {
    if (!/\.(md|markdown|mdown|mkd)$/i.test(file.name)) {
      setNotice("Choose a Markdown file (.md or .markdown).");
      return;
    }
    const serial = ++fileSerial.current;
    stop();
    setOpening(true);
    setNotice("");
    try {
      const source = new TextDecoder("utf-8", { fatal: true }).decode(
        await file.arrayBuffer(),
      );
      if (serial !== fileSerial.current) return;
      const narration = parseMarkdown(source);
      setDoc({ name: file.name, source, narration, builtIn: false });
      setState(idle);
      setView("source");
      if (!narration.chunks.length)
        setNotice(
          "This document has no text to read aloud. Try a file with headings or paragraphs.",
        );
    } catch {
      if (serial === fileSerial.current)
        setNotice(
          "Could not read this file. Save it as UTF-8 Markdown and try again.",
        );
    } finally {
      if (serial === fileSerial.current) setOpening(false);
    }
  }
  function drop(e: DragEvent) {
    e.preventDefault();
    dragDepth.current = 0;
    setDrag(false);
    const file = e.dataTransfer.files[0];
    if (file) void openFile(file);
  }
  function play() {
    if (active) {
      stop();
      return;
    }
    setNotice("");
    stopSample();
    if (state.wav && wavUrl && !partial && replay.current) {
      replay.current.currentTime = 0;
      void replay.current.play().catch((e) => setNotice(String(e)));
      return;
    }
    if (!session.current || !doc.narration.chunks.length) return;
    void session.current
      .start(doc.narration.chunks, true)
      .catch((e) => setNotice(String(e)));
  }
  async function preview() {
    if (samplePlaying) {
      stopSample();
      return;
    }
    try {
      await clip.current?.play();
    } catch {
      setNotice("The voice preview could not play. Please try again.");
    }
  }
  const words = doc.narration.text.trim().split(/\s+/u).filter(Boolean).length;
  const phaseLabel = opening
    ? "Opening file"
    : replaying
      ? "Playing WAV"
      : {
          idle: "Ready",
          loading: "Loading voice",
          generating: "Generating speech",
          playing: "Playing",
          ready: "WAV ready",
          stopped: "Stopped",
          error: "Playback error",
        }[state.phase];
  const percent =
    state.progress === null ? null : Math.round(state.progress * 100);
  const message = notice || state.error;
  return (
    <div className="site">
      <header className="mast">
        <Logo />
        <nav aria-label="Project">
          <a href={repo + "/releases/latest"}>
            Desktop app <ArrowUpRight />
          </a>
          <a href={repo} aria-label="GitHub repository">
            <GitFork />
            <span>GitHub</span>
          </a>
        </nav>
      </header>
      <main>
        <div className="headline">
          <h1>
            Markdown to speech<span>.</span>
          </h1>
          <p>Open a document. Listen with Heart. Save the WAV.</p>
        </div>
        <div className="desk">
          <section
            className={"document" + (drag ? " dragging" : "")}
            aria-labelledby="doc-label"
            onDragOver={(e) => {
              e.preventDefault();
              e.dataTransfer.dropEffect = "copy";
            }}
            onDragEnter={(e) => {
              e.preventDefault();
              if (e.dataTransfer.types.includes("Files")) {
                dragDepth.current++;
                setDrag(true);
              }
            }}
            onDragLeave={(e) => {
              e.preventDefault();
              dragDepth.current = Math.max(0, dragDepth.current - 1);
              if (!dragDepth.current) setDrag(false);
            }}
            onDrop={drop}
          >
            <div className="panel-title">
              <h2 id="doc-label">
                <FileText /> Document
              </h2>
              <button
                className="open"
                onClick={() => openInput.current?.click()}
              >
                <FolderOpen /> Open Markdown
              </button>
            </div>
            <input
              ref={openInput}
              type="file"
              accept=".md,.markdown,.mdown,.mkd,text/markdown"
              hidden
              onChange={(e) => {
                const file = e.target.files?.[0];
                e.target.value = "";
                if (file) void openFile(file);
              }}
            />
            <div className="file-meta">
              <span title={doc.name}>{doc.name}</span>
              <small>
                {doc.builtIn
                  ? "Example file"
                  : words.toLocaleString() + " words"}
              </small>
            </div>
            <div className="views" aria-label="Document view">
              <button
                aria-pressed={view === "source"}
                onClick={() => setView("source")}
              >
                Source
              </button>
              <button
                aria-pressed={view === "narration"}
                onClick={() => setView("narration")}
              >
                Narration
              </button>
            </div>
            <div
              className={"page " + view}
              tabIndex={0}
              aria-label={view === "source" ? "Markdown source" : "Spoken text"}
            >
              {(view === "source" ? doc.source : doc.narration.text)
                .slice(0, 30000)
                .split(/\r?\n/)
                .map((line, i) => (
                  <div
                    key={i}
                    className={
                      view === "source" && /^#{1,6}\s/.test(line)
                        ? "md-heading"
                        : ""
                    }
                  >
                    {line || "\u00a0"}
                  </div>
                ))}
              {(view === "source" ? doc.source : doc.narration.text).length >
                30000 && (
                <p className="preview-limit">
                  Preview shows the first 30,000 characters. Playback includes
                  the full text.
                </p>
              )}
            </div>
            <div className="paper-foot">
              <span>
                {doc.narration.chunks.length} spoken{" "}
                {doc.narration.chunks.length === 1 ? "passage" : "passages"}
              </span>
              <span>Drop a Markdown file here</span>
            </div>
            {drag && (
              <div className="drop-cover">
                <FolderOpen /> Drop to open
              </div>
            )}
          </section>
          <section className="output" aria-labelledby="output-label">
            <div className="output-head">
              <h2 id="output-label">
                <AudioLines /> Audio output
              </h2>
              <span className={"phase " + (active ? "on" : "")} role="status">
                <i />
                {phaseLabel}
              </span>
            </div>
            <div className="voice">
              <div>
                <h3>Heart</h3>
                <p>
                  Kokoro <span> / </span> English (US)
                </p>
              </div>
              <button
                className="preview"
                disabled={active}
                onClick={() => void preview()}
                aria-label={
                  samplePlaying ? "Stop voice preview" : "Preview Heart voice"
                }
                title={
                  samplePlaying ? "Stop voice preview" : "Preview Heart voice"
                }
              >
                {samplePlaying ? <Square /> : <Volume2 />}
              </button>
            </div>
            <div
              className={"scope " + (samplePlaying ? "is-previewing" : "")}
              aria-label="Waveform of the Heart voice sample"
            >
              <div className="bars" aria-hidden="true">
                {signature.map((p, i) => (
                  <i
                    key={i}
                    style={
                      { "--height": Math.max(2, p) + "%" } as CSSProperties
                    }
                  />
                ))}
              </div>
              <div className="scope-foot">
                <span>Voice sample</span>
                <span>4.10 s</span>
              </div>
            </div>
            <div className="transport">
              <button
                className="play"
                onClick={play}
                disabled={opening || !doc.narration.chunks.length}
              >
                {active ? <Square /> : <Play />}
                {active
                  ? "Stop playback"
                  : partial
                    ? "Read again"
                    : "Play document"}
              </button>
              {state.wav && wavUrl && !opening ? (
                <a
                  className="save"
                  download={
                    doc.name.replace(/\.[^.]*$/, "") +
                    (partial ? "-partial.wav" : ".wav")
                  }
                  href={wavUrl}
                >
                  <ArrowDownToLine />{" "}
                  {partial ? "Save partial WAV" : "Save WAV"}
                </a>
              ) : (
                <button className="save" disabled>
                  <ArrowDownToLine /> Save WAV
                </button>
              )}
            </div>
            <div className="engine-note" role="status">
              {state.phase === "loading" ? (
                <>
                  <LoaderCircle className="spin" />
                  Loading Heart{percent !== null ? " · " + percent + "%" : "…"}
                </>
              ) : busy ? (
                <>
                  <AudioLines />
                  {state.generated} / {state.total} passages generated ·{" "}
                  {time(state.seconds)}
                </>
              ) : partial ? (
                <>
                  {state.generated} / {state.total} passages saved ·{" "}
                  {time(state.seconds)}
                </>
              ) : state.wav ? (
                <>
                  <Check />
                  Recording ready · {time(state.seconds)}
                </>
              ) : (
                <>First play downloads the voice model (~92 MB).</>
              )}
            </div>
            <audio
              ref={clip}
              src={sample}
              preload="none"
              onPlaying={() => setSamplePlaying(true)}
              onPause={() => setSamplePlaying(false)}
              onEnded={() => setSamplePlaying(false)}
            />
            <audio
              ref={replay}
              src={wavUrl || undefined}
              preload="none"
              onPlaying={() => setReplaying(true)}
              onPause={() => setReplaying(false)}
              onEnded={() => setReplaying(false)}
            />
          </section>
        </div>
        {message && (
          <div className="error" role="alert">
            <span>{message}</span>
            {notice && (
              <button
                aria-label="Dismiss message"
                onClick={() => setNotice("")}
              >
                <X />
              </button>
            )}
          </div>
        )}
        <p className="privacy">Your file and audio stay in this browser.</p>
      </main>
      <footer>
        <a href={repo + "/releases/tag/orca-speech-v1.0.0"}>
          Orca speech for Windows <ArrowUpRight />
        </a>
        <a href="https://othmanadi.com">
          Ahmad Othman Ammar Adi <ArrowUpRight />
        </a>
        <a href={repo + "/blob/main/LICENSE"}>
          MIT license <ArrowUpRight />
        </a>
      </footer>
    </div>
  );
}
