"""Persistent newline-delimited JSON synthesis worker. Stdout is protocol only."""
import json
import sys
import wave

_voice_key = None
_voice = None


def render(request):
    global _voice_key, _voice
    engine = request["engine"]
    key = (engine, request["model"], request["config"])
    if key != _voice_key:
        if engine == "piper":
            from piper import PiperVoice
            _voice = PiperVoice.load(key[1], config_path=key[2])
        elif engine == "kokoro":
            from kokoro_onnx import Kokoro
            _voice = Kokoro(key[1], key[2])
        else:
            raise ValueError(f"unsupported engine: {engine}")
        _voice_key = key
    speaker = request.get("speaker", "")
    if engine == "piper":
        from piper.config import SynthesisConfig
        settings = SynthesisConfig(speaker_id=int(speaker) if speaker not in (None, "") else None)
        with wave.open(request["output"], "wb") as output:
            _voice.synthesize_wav(request["text"], output, settings)
    else:
        import soundfile
        samples, rate = _voice.create(request["text"], voice=speaker or "af_heart", lang=request.get("language") or "en-us")
        soundfile.write(request["output"], samples, rate, subtype="PCM_16")


def main():
    for line in sys.stdin:
        try:
            request = json.loads(line)
            render(request)
            response = {"ok": True}
        except Exception as exc:
            response = {"ok": False, "error": f"{type(exc).__name__}: {exc}"}
        print(json.dumps(response, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    main()
