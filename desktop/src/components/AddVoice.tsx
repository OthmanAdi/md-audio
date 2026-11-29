import { useState } from "react";
import { open as chooseFile } from "@tauri-apps/plugin-dialog";
import { useMutation } from "@tanstack/react-query";
import { Plus, FolderOpen } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";
import { command, filename } from "@/lib/desk";

export function AddVoice({
  disabled,
  aliases,
  onAdded,
}: {
  disabled: boolean;
  aliases: string[];
  onAdded: (alias: string) => Promise<void>;
}) {
  const [show, setShow] = useState(false);
  const [engine, setEngine] = useState("piper");
  const [name, setName] = useState("");
  const [model, setModel] = useState("");
  const [config, setConfig] = useState("");
  const [speaker, setSpeaker] = useState("af_heart");
  const [language, setLanguage] = useState("en-us");
  const [error, setError] = useState("");
  const alias = engine + ":" + name.trim();
  const kokoro = engine === "kokoro";
  const add = useMutation({
    mutationFn: async () => {
      if (aliases.includes(alias))
        throw Error("That voice name already exists. Choose a different name.");
      await command("add_voice", {
        alias,
        model,
        config: config || null,
        speaker: kokoro ? speaker.trim() : null,
        language: kokoro ? language.trim() : null,
      });
      await onAdded(alias);
      setShow(false);
    },
    onError: (e) => setError(String(e instanceof Error ? e.message : e)),
  });
  async function pick(isConfig: boolean) {
    try {
      const extension = isConfig ? (kokoro ? "bin" : "json") : "onnx";
      const path = await chooseFile({
        multiple: false,
        filters: [{ name: extension.toUpperCase(), extensions: [extension] }],
      });
      if (!path) return;
      setError("");
      if (isConfig) setConfig(path);
      else {
        setModel(path);
        setConfig("");
        if (!name)
          setName(kokoro ? speaker : filename(path).replace(/\.onnx$/i, ""));
      }
    } catch (e) {
      setError(String(e));
    }
  }
  return (
    <Dialog
      open={show}
      onOpenChange={(v) => {
        if (!add.isPending) {
          setShow(v);
          setError("");
          if (v) {
            setName("");
            setModel("");
            setConfig("");
            setEngine("piper");
          }
        }
      }}
    >
      <DialogTrigger asChild>
        <Button variant="ghost" className="add-link" disabled={disabled}>
          <Plus size={13} />
          Add voice
        </Button>
      </DialogTrigger>
      <DialogContent className="voice-dialog">
        <DialogHeader>
          <DialogTitle>Add a local voice</DialogTitle>
          <DialogDescription>
            Choose a voice model stored on this computer.
          </DialogDescription>
        </DialogHeader>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            setError("");
            add.mutate();
          }}
        >
          <label htmlFor="engine">Engine</label>
          <NativeSelect
            id="engine"
            value={engine}
            onChange={(e) => {
              setEngine(e.target.value);
              setModel("");
              setConfig("");
              setName("");
            }}
          >
            <NativeSelectOption value="piper">Piper</NativeSelectOption>
            <NativeSelectOption value="kokoro">Kokoro</NativeSelectOption>
          </NativeSelect>
          <label>Voice model</label>
          <Button
            type="button"
            className="model-picker"
            variant="outline"
            onClick={() => pick(false)}
            title={model}
          >
            <FolderOpen />
            {model ? filename(model) : "Choose ONNX file"}
          </Button>
          <label htmlFor="voice-name">Voice name</label>
          <input
            id="voice-name"
            value={name}
            required
            pattern="[^:]+"
            onChange={(e) => setName(e.target.value)}
          />
          {kokoro ? (
            <>
              <label>Voice bank</label>
              <Button
                type="button"
                className="model-picker"
                variant="outline"
                onClick={() => pick(true)}
              >
                <FolderOpen />
                {config ? filename(config) : "Choose voices .bin file"}
              </Button>
              <div className="pair">
                <div>
                  <label htmlFor="speaker">Speaker ID</label>
                  <input
                    id="speaker"
                    required
                    value={speaker}
                    onChange={(e) => setSpeaker(e.target.value)}
                  />
                </div>
                <div>
                  <label htmlFor="language">Language code</label>
                  <input
                    id="language"
                    required
                    value={language}
                    onChange={(e) => setLanguage(e.target.value)}
                  />
                </div>
              </div>
            </>
          ) : (
            <details>
              <summary>Model configuration</summary>
              <p>Piper looks for the matching .onnx.json beside the model.</p>
              <Button
                type="button"
                variant="outline"
                onClick={() => pick(true)}
              >
                {config ? filename(config) : "Choose another JSON file"}
              </Button>
            </details>
          )}
          {error && (
            <p role="alert" className="notice">
              {error}
            </p>
          )}
          <Button
            type="submit"
            className="submit-voice"
            disabled={
              add.isPending || !model || !name.trim() || (kokoro && !config)
            }
          >
            {add.isPending ? "Adding…" : "Add voice"}
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}
