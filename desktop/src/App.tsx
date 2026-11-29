import { useEffect, useEffectEvent, useRef, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  AudioLines,
  FileText,
  FolderOpen,
  Headphones,
  Play,
  Square,
  Download,
  LoaderCircle,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";
import {
  command,
  filename,
  native,
  samples,
  title,
  type Plan,
  type VoiceList,
  type Receipt,
} from "@/lib/desk";
import { AddVoice } from "@/components/AddVoice";
import { waves } from "@/lib/waves";

type Source = { path: string; folder: boolean };
type Track = { url?: string; label: string; path?: string; alias: string };
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const clock = (s: number) =>
  Math.floor(s / 60) + ":" + String(Math.floor(s % 60)).padStart(2, "0");

export default function App() {
  const [dragging, setDragging] = useState(false);
  const [source, setSource] = useState<Source>();
  const [recursive, setRecursive] = useState(false);
  const [selection, setSelection] = useState("");
  const [track, setTrack] = useState<Track>();
  const [playing, setPlaying] = useState(false);
  const [position, setPosition] = useState(0);
  const [duration, setDuration] = useState(0);
  const [first, setFirst] = useState<number>();
  const [notice, setNotice] = useState("");
  const audio = useRef<HTMLAudioElement>(null);
  const generation = useRef(0);
  const completed = useRef<
    { track: Track; duration: number; first?: number } | undefined
  >(undefined);
  const voices = useQuery({
    queryKey: ["voices"],
    queryFn: () => command<VoiceList>("list_voices"),
    enabled: native,
  });
  const aliases = Object.keys(voices.data?.voices || {});
  const preferred = samples
    .map((s) => s.alias)
    .find((a) => aliases.includes(a));
  const voice =
    selection ||
    (aliases.includes(voices.data?.default || "")
      ? voices.data!.default!
      : preferred || voices.data?.default || aliases[0] || "");
  const plan = useQuery({
    queryKey: ["plan", source?.path, recursive],
    queryFn: () =>
      command<Plan>("inspect_inputs", { input: source!.path, recursive }),
    enabled: !!source,
  });
  const docs = plan.data?.documents || [];
  const playable = docs.some((d) => !d.error && d.chunks > 0);
  const render = useMutation({
    mutationFn: async (destination: string | null) => {
      const serial = ++generation.current;
      completed.current = undefined;
      setTrack(undefined);
      setPosition(0);
      setDuration(0);
      setFirst(undefined);
      setNotice("");
      const result = await command<Receipt>(
        destination ? "render_audio" : "play_audio",
        {
          request: {
            input: source!.path,
            voice,
            recursive,
            combine: source!.folder ? "listening-desk.wav" : null,
          },
        }
      );
      if (generation.current !== serial) return;
      const files = result.files || result.documents || [];
      const path =
        result.combined?.status === "ok"
          ? result.combined.output
          : !source!.folder
          ? files.find((f) => f.status === "ok")?.output
          : undefined;
      if (!path)
        throw Error(
          files.find((f) => f.error)?.error ||
            result.error ||
            "No complete recording was produced."
        );
      const row = files.find((f) => f.output === path);
      setDuration(
        result.combined?.frames && result.combined.sample_rate
          ? result.combined.frames / result.combined.sample_rate
          : row?.duration_seconds || 0
      );
      setPosition(0);
      if (typeof result.first_speech_ms === "number")
        setFirst(result.first_speech_ms / 1000);
      const recording = { label: filename(source!.path), path, alias: voice };
      completed.current = {
        track: recording,
        duration:
          result.combined?.frames && result.combined.sample_rate
            ? result.combined.frames / result.combined.sample_rate
            : row?.duration_seconds || 0,
        first:
          typeof result.first_speech_ms === "number"
            ? result.first_speech_ms / 1000
            : undefined,
      };
      setTrack(recording);
      if (destination) {
        await command("save_audio", { path, destination });
        setNotice("Saved to " + destination);
      }
    },
    onError: (e) => setNotice(message(e)),
  });
  useEffect(() => {
    const element = audio.current;
    if (!element || !track?.url) return;
    setPosition(0);
    setDuration(0);
    let current = true;
    element.play().catch((e) => {
      if (current) setNotice(message(e));
    });
    return () => {
      current = false;
      element.pause();
      if (track.url?.startsWith("blob:")) URL.revokeObjectURL(track.url);
    };
  }, [track]);
  function reset(clearRecording = true) {
    if (clearRecording) completed.current = undefined;
    generation.current++;
    audio.current?.pause();
    setTrack(undefined);
    setPosition(0);
    setDuration(0);
    setPlaying(false);
    setFirst(undefined);
    setNotice("");
  }
  function acceptSource(path: string, folder: boolean) {
    reset();
    setRecursive(false);
    setSource({ path, folder });
  }
  const drop = useEffectEvent(async (paths: string[]) => {
    if (render.isPending) return;
    if (paths.length !== 1) {
      setNotice("Drop one Markdown file or one folder at a time.");
      return;
    }
    try {
      const { folder } = await command<{ folder: boolean }>("source_info", {
        path: paths[0],
      });
      acceptSource(paths[0], folder);
    } catch (e) {
      setNotice(message(e));
    }
  });
  useEffect(() => {
    if (!native) return;
    let live = true;
    const unlisten = getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        if (!live) return;
        setDragging(payload.type === "enter" || payload.type === "over");
        if (payload.type === "drop") void drop(payload.paths);
      })
      .catch((e) => {
        if (live) setNotice(message(e));
        return () => {};
      });
    return () => {
      live = false;
      void unlisten.then((fn) => fn());
    };
  }, []);
  async function choose(folder: boolean) {
    try {
      if (!native)
        throw Error("Open the Windows app to select files on your computer.");
      const path = await open({
        directory: folder,
        multiple: false,
        ...(!folder && {
          filters: [{ name: "Markdown", extensions: ["md", "markdown"] }],
        }),
      });
      if (path) acceptSource(path, folder);
    } catch (e) {
      setNotice(message(e));
    }
  }
  async function primary() {
    if (render.isPending) {
      try {
        const stopped = await command<boolean>("cancel_render");
        if (stopped) {
          reset();
          setNotice(render.variables ? "Export stopped." : "Playback stopped.");
        }
      } catch (e) {
        setNotice(message(e));
      }
    } else if (track && playing) {
      audio.current?.pause();
      if (audio.current) audio.current.currentTime = 0;
      finishPreview();
    } else if (track?.path && !track.url && duration > 300) {
      render.mutate(null);
    } else if (track?.path && !track.url) {
      const serial = ++generation.current;
      try {
        const bytes = await command<ArrayBuffer>("read_audio", {
          path: track.path,
        });
        if (generation.current === serial)
          setTrack({
            ...track,
            url: URL.createObjectURL(new Blob([bytes], { type: "audio/wav" })),
          });
      } catch (e) {
        setNotice(message(e));
      }
    } else if (track && (track.path || !source)) {
      audio.current?.play().catch((e) => setNotice(message(e)));
    } else if (!source) {
      await choose(false);
    } else render.mutate(null);
  }
  async function saveWav() {
    const existing = track?.path || completed.current?.track.path;
    if (!source && !existing) return;
    try {
      const destination = await save({
        defaultPath: existing
          ? filename(existing)
          : filename(source!.path).replace(/\.(md|markdown)$/i, "") + ".wav",
        filters: [{ name: "WAV audio", extensions: ["wav"] }],
      });
      if (destination) {
        if (existing) {
          await command("save_audio", { path: existing, destination });
          setNotice("Saved to " + destination);
        } else {
          render.mutate(destination);
        }
      }
    } catch (e) {
      setNotice(message(e));
    }
  }
  function finishPreview() {
    if (track?.path || !completed.current) return;
    const saved = completed.current;
    setTrack(saved.track);
    setDuration(saved.duration);
    setPosition(0);
    setFirst(saved.first);
  }
  function preview(s: (typeof samples)[number]) {
    if (track?.alias === s.alias && !track.path && playing) {
      audio.current?.pause();
      finishPreview();
      return;
    }
    reset(false);
    setTrack({
      url: "/samples/" + s.file + ".wav",
      label: "The night train",
      alias: s.alias,
    });
  }
  const busy = render.isPending;
  const issue =
    notice ||
    (native && voices.isSuccess && !aliases.length
      ? "Choose Add voice to connect your first local model."
      : "") ||
    (plan.error && message(plan.error)) ||
    (voices.error && message(voices.error)) ||
    "";
  return (
    <div className="shell">
      <header>
        <div className="brand">
          <AudioLines size={25} strokeWidth={2.7} /> md-audio
        </div>
        <span className="local">
          <i /> Local audio
        </span>
      </header>
      <main>
        <div className="intro">
          <h1>
            Listening desk<span>.</span>
          </h1>
          <p>Turn a Markdown document into a recording.</p>
        </div>
        <section className="desk" aria-label="Recording desk">
          <div className="setup">
            <div
              className={
                "field source" + (dragging && !busy ? " dragging" : "")
              }
            >
              <label>Source</label>
              <div className="source-line">
                <Button
                  className="pick"
                  variant="outline"
                  onClick={() => choose(false)}
                  disabled={busy}
                >
                  <FileText />
                  {source
                    ? filename(source.path)
                    : dragging && !busy
                    ? "Drop to open"
                    : "Choose Markdown"}
                </Button>
                <Button
                  className="folder"
                  variant="outline"
                  title="Open a folder"
                  aria-label="Open a folder"
                  onClick={() => choose(true)}
                  disabled={busy}
                >
                  <FolderOpen /> Folder
                </Button>
              </div>
              {source?.folder && (
                <label className="recursive">
                  <input
                    type="checkbox"
                    checked={recursive}
                    disabled={busy}
                    onChange={(e) => {
                      reset();
                      setRecursive(e.target.checked);
                    }}
                  />{" "}
                  Include subfolders
                </label>
              )}
            </div>
            <div className="field">
              <div className="voice-label">
                <label htmlFor="voice">Reading voice</label>
                <AddVoice
                  disabled={busy || !native}
                  aliases={aliases}
                  onAdded={async (alias) => {
                    await voices.refetch();
                    reset();
                    setSelection(alias);
                  }}
                />
              </div>
              <NativeSelect
                id="voice"
                className="voice"
                value={voice}
                disabled={busy || !aliases.length}
                onChange={(e) => {
                  reset();
                  setSelection(e.target.value);
                }}
              >
                {!aliases.length && (
                  <NativeSelectOption value="">
                    {voices.isFetching
                      ? "Loading voices…"
                      : "No configured voices"}
                  </NativeSelectOption>
                )}
                {aliases.map((a) => (
                  <NativeSelectOption value={a} key={a}>
                    {title(a)} · {voices.data!.voices[a].engine}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </div>
          </div>
          {source && (
            <details className="chapter">
              <summary>
                {plan.isFetching
                  ? "Checking Markdown…"
                  : docs.length +
                    " document" +
                    (docs.length === 1 ? "" : "s") +
                    " · " +
                    docs.reduce((a, d) => a + d.chunks, 0) +
                    " spoken chunks"}
              </summary>
              {docs.map((d) => (
                <div key={d.source}>
                  {d.source} · {d.chunks} chunks{" "}
                  {d.error || d.warnings.join(" · ")}
                </div>
              ))}
            </details>
          )}
          <div className="transport">
            <div className="record" aria-hidden="true">
              <i />
            </div>
            <div className="now">
              <small>
                {busy
                  ? render.variables
                    ? "Exporting WAV"
                    : "Live playback"
                  : playing
                  ? "Now playing"
                  : track
                  ? "Ready to replay"
                  : "Playback"}
              </small>
              <h2>
                {track?.label ||
                  (source ? filename(source.path) : "Drop a file or folder")}
              </h2>
              <p>
                {track
                  ? title(track.alias)
                  : busy
                  ? "Preparing your recording…"
                  : "WAV audio"}
              </p>
            </div>
            <div className="actions">
              <Button
                className="primary"
                onClick={primary}
                disabled={!track && !busy && !!source && (!playable || !voice)}
              >
                {busy ? (
                  <LoaderCircle className="spin" />
                ) : playing ? (
                  <Square />
                ) : (
                  <Play />
                )}
                {busy
                  ? "Stop"
                  : playing
                  ? "Stop"
                  : source || track
                  ? "Play"
                  : "Open file"}
              </Button>
              {(track?.path || (source && playable && voice)) && (
                <Button
                  className="save"
                  disabled={busy}
                  onClick={saveWav}
                  variant="ghost"
                  title={
                    source?.folder
                      ? "Save one combined WAV for this folder"
                      : "Save the recording as a WAV"
                  }
                >
                  <Download /> Save WAV
                </Button>
              )}
            </div>
          </div>
          <div className="timeline">
            <span>{clock(position)}</span>
            <input
              aria-label="Playback position"
              type="range"
              min="0"
              max={duration || 1}
              step=".01"
              value={position}
              disabled={!track?.url || !duration}
              onChange={(e) => {
                if (audio.current)
                  audio.current.currentTime = Number(e.target.value);
              }}
            />
            <span>{clock(duration)}</span>
          </div>
          {first !== undefined && (
            <div className="timing">
              Playback started in {first.toFixed(2)} s
            </div>
          )}
          <audio
            ref={audio}
            src={track?.url}
            onPlaying={() => setPlaying(true)}
            onPause={() => setPlaying(false)}
            onEnded={() => {
              setPlaying(false);
              finishPreview();
            }}
            onTimeUpdate={() => setPosition(audio.current?.currentTime || 0)}
            onLoadedMetadata={() => setDuration(audio.current?.duration || 0)}
          />
        </section>
        {issue && (
          <p className="notice" role="status">
            {issue}
          </p>
        )}
        <section className="library">
          <div className="library-heading">
            <Headphones size={22} />
            <h2>Voice samples</h2>
          </div>
          <div className="samples">
            {samples.map((s, i) => (
              <button
                key={s.alias}
                disabled={busy}
                className={"sample tone" + i}
                onClick={() => preview(s)}
                aria-label={"Preview " + title(s.alias) + " voice"}
              >
                <span className="sample-top">
                  <span>
                    {s.language} · {s.region}
                  </span>
                  <span className="mini-play">
                    {track?.alias === s.alias && !track.path && playing ? (
                      <Square size={13} />
                    ) : (
                      <Play size={13} />
                    )}
                  </span>
                </span>
                <strong>{title(s.alias)}</strong>
                <span className="wave" aria-hidden="true">
                  {waves[s.file].map((v, j) => (
                    <i key={j} style={{ height: 2 + v * 27 + "px" }} />
                  ))}
                </span>
                <span className="sample-foot">
                  <span>{title(s.alias.split(":")[0])}</span>
                  <span>{s.seconds.toFixed(2)} s</span>
                </span>
              </button>
            ))}
          </div>
        </section>
      </main>
    </div>
  );
}
