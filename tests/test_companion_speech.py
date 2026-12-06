import json
import os
import queue
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from companion import speech


VOICE = {
    "engine": "piper",
    "model": "example.onnx",
    "config": "example.onnx.json",
    "speaker": "",
    "language": "en-US",
}


class VoiceRegistryTests(unittest.TestCase):
    def test_reads_versioned_md_audio_registry(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.dict(os.environ, {"APPDATA": directory}):
                self.assertEqual(speech.read_voice_registry(), (None, {}))
                registry = Path(directory) / "md-audio" / "voices.json"
                registry.parent.mkdir()
                registry.write_text(
                    json.dumps({"version": 1, "default": "piper:test", "voices": {"piper:test": VOICE}}),
                    encoding="utf-8",
                )
                self.assertEqual(speech.read_voice_registry(), ("piper:test", {"piper:test": VOICE}))

    def test_rejects_malformed_or_unsupported_registry(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.dict(os.environ, {"APPDATA": directory}):
                registry = Path(directory) / "md-audio" / "voices.json"
                registry.parent.mkdir()
                for document in ('{"version":', '{"version": 2, "voices": {}}', "null"):
                    with self.subTest(document=document):
                        registry.write_text(document, encoding="utf-8")
                        with self.assertRaises(ValueError):
                            speech.read_voice_registry()


class KokoroSynthesisTests(unittest.TestCase):
    def test_splits_expanded_phonemes_without_losing_symbols_or_rephonemizing(self):
        for phonemes in ("dˈʌbəljuː " * 120, "ɡ" * 1400, "ɐ" * 509):
            with self.subTest(phoneme_count=len(phonemes)):
                phonemized = []
                synthesized = []

                def phonemize(text, language):
                    phonemized.append((text, language))
                    return phonemes

                def create(text, *, voice, is_phonemes):
                    self.assertTrue(is_phonemes)
                    self.assertEqual(voice, "af_heart")
                    self.assertLessEqual(len(text), 508)
                    synthesized.append(text)
                    return len(synthesized), 24_000

                model = SimpleNamespace(tokenizer=SimpleNamespace(phonemize=phonemize), create=create)
                with patch.dict(sys.modules, {"kokoro_onnx.config": SimpleNamespace(MAX_PHONEME_LENGTH=510)}):
                    result = list(speech._kokoro_audio(model, {"language": "en-gb"}, "Selected source."))

                self.assertEqual(phonemized, [("Selected source.", "en-gb")])
                self.assertGreater(len(synthesized), 1)
                self.assertEqual("".join("".join(synthesized).split()), "".join(phonemes.split()))
                self.assertEqual(result, [(index, 24_000) for index in range(1, len(synthesized) + 1)])

    def test_skips_source_without_speakable_phonemes(self):
        tokenizer = SimpleNamespace(phonemize=lambda _text, _language: "  ")
        model = SimpleNamespace(tokenizer=tokenizer)
        with patch.dict(sys.modules, {"kokoro_onnx.config": SimpleNamespace(MAX_PHONEME_LENGTH=510)}):
            self.assertEqual(list(speech._kokoro_audio(model, {}, "...")), [])

class FakePlayer:
    def __init__(self, rate):
        self.rate = rate
        self.writes = []
        self.interrupted = threading.Event()
        self.closed = threading.Event()

    def write(self, pcm, canceled):
        if not canceled.is_set():
            self.writes.append(pcm)

    def finish(self, _canceled):
        pass

    def interrupt(self):
        self.interrupted.set()

    def close(self):
        self.closed.set()


class SpeechServiceTests(unittest.TestCase):
    def setUp(self):
        self.statuses = queue.Queue()
        self.audio = []
        self.selections = []
        self.models = []
        self.synth_handler = self.synthesize

        def load(engine, model, config):
            key = (engine, model, config)
            self.models.append(key)
            return key

        def synthesize(model, voice, text):
            return self.synth_handler(model, voice, text)

        def open_player(rate):
            device = FakePlayer(rate)
            self.audio.append(device)
            return device

        for name, substitute in (
            ("_load_model", load),
            ("_synthesize", synthesize),
            ("_WaveOut", open_player),
        ):
            mock = patch.object(speech, name, substitute)
            mock.start()
            self.addCleanup(mock.stop)

        self.on_status = lambda event, detail: self.statuses.put((event, detail))
        self.service = speech.SpeechService(lambda event, detail: self.on_status(event, detail))
        self.addCleanup(self.service.close)

    def synthesize(self, _model, _voice, text):
        self.selections.append(text)
        yield 24_000, b"\x00\x00"

    def wait_for_event(self, expected):
        events = []
        while True:
            try:
                event, detail = self.statuses.get(timeout=5)
            except queue.Empty:
                self.fail(f"Timed out waiting for {expected}. Events received: {events!r}")
            events.append((event, detail))
            if event == expected:
                return events

    def test_long_plain_text_is_split_and_model_reused(self):
        selection = "Guten Morgen 🙂!\n\n```\n<angle> | CODE_42\n```\n" + (
            "Longer text, in consecutive sentences. " * 27
        )
        self.service.speak(selection, "piper:test", VOICE)
        self.wait_for_event("finished")

        self.assertGreater(len(self.selections), 2)
        self.assertLessEqual(len(self.selections[0]), 260)
        self.assertTrue(all(len(item) <= 480 for item in self.selections))
        self.assertEqual(" ".join(self.selections).split(), selection.split())

        self.service.speak("Another selection", "piper:another-alias", VOICE)
        self.wait_for_event("finished")
        self.assertEqual(len(self.models), 1)
        self.assertEqual(self.selections[-1], "Another selection")
        self.assertTrue(all(player.closed.is_set() for player in self.audio))

    def test_unbroken_unicode_text_is_split_without_loss(self):
        selection = "你好🙂" * 250
        self.service.speak(selection, "piper:test", VOICE)
        self.wait_for_event("finished")
        self.assertGreater(len(self.selections), 1)
        self.assertEqual("".join(self.selections), selection)
        self.assertTrue(all(len(item) <= 480 for item in self.selections))

    def test_interrupts_current_audio_while_synthesis_is_busy_and_keeps_only_latest_request(self):
        second_chunk_entered = threading.Event()
        release_chunk = threading.Event()
        self.addCleanup(release_chunk.set)

        def blocked(_model, _voice, text):
            self.selections.append(text)
            if text == "Old selection":
                yield 24_000, b"\x01\x00"
                second_chunk_entered.set()
                if not release_chunk.wait(5):
                    raise RuntimeError("The test did not release synthesis")
            yield 24_000, b"\x02\x00"

        self.synth_handler = blocked
        self.service.speak("Old selection", "piper:test", VOICE)
        self.assertTrue(second_chunk_entered.wait(5))

        self.service.speak("Superseded pending selection", "piper:test", VOICE)
        self.service.speak("Latest selection", "piper:test", VOICE)
        self.assertTrue(self.audio[0].interrupted.wait(1))
        release_chunk.set()

        events = self.wait_for_event("finished")
        self.assertEqual(self.selections, ["Old selection", "Latest selection"])
        self.assertEqual(self.audio[0].writes, [b"\x01\x00"])
        self.assertEqual([event for event, _ in events].count("speaking"), 2)
        self.assertTrue(self.audio[0].closed.is_set())

    def test_request_canceled_before_voice_load_skips_loading_that_model(self):
        def replace_on_loading(event, detail):
            self.statuses.put((event, detail))
            if event == "loading":
                self.on_status = lambda event, detail: self.statuses.put((event, detail))
                new_voice = {**VOICE, "model": "new-voice.onnx"}
                self.service.speak("Latest selection", "piper:test", new_voice)

        self.on_status = replace_on_loading
        self.service.speak("Superseded selection", "piper:test", VOICE)
        self.wait_for_event("finished")

        self.assertEqual(self.selections, ["Latest selection"])
        self.assertEqual(len(self.models), 1)
        self.assertEqual(self.models[0][1], "new-voice.onnx")

    def test_warm_loads_voice_without_synthesizing_and_reuses_it_on_first_selection(self):
        self.service.warm("piper:test", VOICE)
        events = self.wait_for_event("ready")

        self.assertEqual([event for event, _ in events], ["loading", "ready"])
        self.assertEqual(len(self.models), 1)
        self.assertEqual(self.selections, [])
        self.assertEqual(self.audio, [])

        self.service.speak("First selection", "piper:test", VOICE)
        events = self.wait_for_event("finished")

        self.assertEqual(len(self.models), 1)
        self.assertEqual(self.selections, ["First selection"])
        self.assertEqual([event for event, _ in events], ["speaking", "finished"])

    def test_speech_replaces_a_queued_warm_without_loading_its_model(self):
        synthesis_entered = threading.Event()
        release_synthesis = threading.Event()

        def blocked(_model, _voice, text):
            self.selections.append(text)
            if text == "Earlier selection":
                synthesis_entered.set()
                if not release_synthesis.wait(5):
                    raise RuntimeError("The test did not release synthesis")
            yield 24_000, b"\x00\x00"

        self.synth_handler = blocked
        self.service.speak("Earlier selection", "piper:test", VOICE)
        try:
            self.assertTrue(synthesis_entered.wait(5))
            self.service.warm("piper:queued", {**VOICE, "model": "queued.onnx"})
            self.service.speak("Latest selection", "piper:latest", {**VOICE, "model": "latest.onnx"})
        finally:
            release_synthesis.set()

        events = self.wait_for_event("finished")
        self.assertEqual([key[1] for key in self.models], [VOICE["model"], "latest.onnx"])
        self.assertEqual(self.selections, ["Earlier selection", "Latest selection"])
        self.assertNotIn("ready", [event for event, _ in events])

    def test_speech_reuses_an_in_flight_warm_without_emitting_stale_ready(self):
        load_entered = threading.Event()
        release_load = threading.Event()

        def blocked(engine, model, config):
            key = (engine, model, config)
            self.models.append(key)
            load_entered.set()
            if not release_load.wait(5):
                raise RuntimeError("The test did not release model load")
            return key

        with patch.object(speech, "_load_model", blocked):
            self.service.warm("piper:test", VOICE)
            try:
                self.assertTrue(load_entered.wait(5))
                self.service.speak("Superseded selection", "piper:test", VOICE)
                self.service.speak("Latest selection", "piper:test", VOICE)
            finally:
                release_load.set()

            events = self.wait_for_event("finished")
            self.assertEqual(len(self.models), 1)
            self.assertEqual(self.selections, ["Latest selection"])
            self.assertEqual([event for event, _ in events], ["loading", "speaking", "finished"])

    def test_stop_cancels_audio_and_emits_stopped(self):
        def blocked(rate):
            player = FakePlayer(rate)
            player.finish = lambda canceled: canceled.wait(5)
            self.audio.append(player)
            return player

        with patch.object(speech, "_WaveOut", blocked):
            self.service.speak("Read me", "piper:test", VOICE)
            self.wait_for_event("speaking")
            self.service.stop()
            self.wait_for_event("stopped")

            self.assertTrue(self.audio[0].interrupted.wait(1))
            self.assertTrue(self.audio[0].closed.wait(1))
            self.assertTrue(self.statuses.empty())

    def test_does_not_expose_text_in_engine_errors_and_worker_recovers(self):
        selection = "Private plain text"

        def fail(_model, _voice, text):
            raise RuntimeError(text)

        self.synth_handler = fail
        self.service.speak(selection, "piper:test", VOICE)
        self.assertNotIn(selection, str(self.wait_for_event("error")))

        self.synth_handler = self.synthesize
        self.service.speak("Next", "piper:test", VOICE)
        self.wait_for_event("finished")

    def test_close_cancels_audio_and_ignores_subsequent_requests(self):
        def blocked(rate):
            player = FakePlayer(rate)
            player.finish = lambda canceled: canceled.wait(5)
            self.audio.append(player)
            return player

        with patch.object(speech, "_WaveOut", blocked):
            self.service.speak("Read me", "piper:test", VOICE)
            self.wait_for_event("speaking")
            self.service.close()
            self.assertTrue(self.audio[0].interrupted.wait(1))
            self.assertTrue(self.audio[0].closed.wait(1))
            self.service.speak("After close", "piper:test", VOICE)
            self.assertEqual(self.selections, ["Read me"])
            self.assertTrue(self.statuses.empty())


if __name__ == "__main__":
    unittest.main()
