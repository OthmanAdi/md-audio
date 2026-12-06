import queue
import threading
import unittest

from companion.selection import SelectionGate, WindowsSelectionWatcher


class SelectionGateTests(unittest.TestCase):
    def setUp(self):
        self.gate = SelectionGate(settle_seconds=0.1, timeout_seconds=1.5)

    def gesture(self, sequence=10):
        self.gate.begin(window=100, sequence=sequence, allowed=True, foreground=100, point=(10, 10))
        self.gate.end(window=100, foreground=100, now=1.0, point=(40, 10))

    def test_reads_fresh_orca_clipboard_only_after_it_settles(self):
        self.gesture()
        self.assertIsNone(self.gate.observe(100, 11, True, 1.03))
        self.assertEqual(self.gate.observe(100, 11, True, 1.14), 11)
        self.assertIsNone(self.gate.observe(100, 11, True, 1.30))

    def test_never_reads_stale_clipboard_for_empty_selection(self):
        self.gesture()
        self.assertIsNone(self.gate.observe(100, 10, True, 1.1))
        self.assertIsNone(self.gate.observe(100, 10, True, 3.0))
        self.assertIsNone(self.gate.observe(100, 11, True, 3.2))

    def test_foreign_clipboard_writer_cancels_the_gesture(self):
        self.gesture()
        self.assertIsNone(self.gate.observe(100, 11, False, 1.1))
        self.assertIsNone(self.gate.observe(100, 12, True, 1.3))

    def test_focus_change_or_mismatched_release_discards_the_gesture(self):
        self.gesture()
        self.assertIsNone(self.gate.observe(200, 11, True, 1.1))
        self.assertIsNone(self.gate.observe(100, 11, True, 1.3))
        self.gate.begin(window=100, sequence=20, allowed=True, foreground=100, point=(10, 10))
        self.gate.end(window=200, foreground=100, now=2.0, point=(40, 10))
        self.assertIsNone(self.gate.observe(100, 21, True, 2.2))

    def test_click_outside_orca_is_ignored(self):
        self.gate.begin(window=200, sequence=10, allowed=False, foreground=200, point=(10, 10))
        self.gate.end(window=200, foreground=200, now=1.0, point=(40, 10))
        self.assertIsNone(self.gate.observe(200, 11, True, 1.2))

    def test_plain_click_does_not_arm_clipboard_capture(self):
        self.gate.begin(window=100, sequence=10, allowed=True, foreground=100, point=(10, 10))
        self.gate.end(window=100, foreground=100, now=1.0, point=(11, 11))
        self.assertIsNone(self.gate.observe(100, 11, True, 1.2))

    def test_drag_must_start_in_foreground_orca_window(self):
        self.gate.begin(window=100, sequence=10, allowed=True, foreground=200, point=(10, 10))
        self.gate.end(window=100, foreground=100, now=1.0, point=(40, 10))
        self.assertIsNone(self.gate.observe(100, 11, True, 1.2))

    def test_two_different_clipboard_updates_are_ambiguous_and_discarded(self):
        self.gesture()
        self.assertIsNone(self.gate.observe(100, 11, True, 1.02))
        self.assertIsNone(self.gate.observe(100, 12, True, 1.09))
        self.assertIsNone(self.gate.observe(100, 12, True, 1.15))
        self.assertIsNone(self.gate.observe(100, 12, True, 1.20))

    def test_new_gesture_supersedes_a_pending_selection(self):
        self.gesture()
        self.assertIsNone(self.gate.observe(100, 11, True, 1.02))
        self.gate.begin(window=100, sequence=11, allowed=True, foreground=100, point=(10, 10))
        self.gate.end(window=100, foreground=100, now=1.1, point=(40, 10))
        self.assertIsNone(self.gate.observe(100, 11, True, 1.3))
        self.assertIsNone(self.gate.observe(100, 12, True, 1.31))
        self.assertEqual(self.gate.observe(100, 12, True, 1.42), 12)

    def test_an_identical_text_can_be_read_again_if_sequence_changes(self):
        self.gesture()
        self.gate.observe(100, 11, True, 1.01)
        self.assertEqual(self.gate.observe(100, 11, True, 1.12), 11)
        self.gate.begin(window=100, sequence=11, allowed=True, foreground=100, point=(10, 10))
        self.gate.end(window=100, foreground=100, now=2.0, point=(40, 10))
        self.gate.observe(100, 12, True, 2.01)
        self.assertEqual(self.gate.observe(100, 12, True, 2.12), 12)


class WatcherPauseTests(unittest.TestCase):
    def test_paused_watcher_does_not_inspect_a_pending_clipboard(self):
        watcher = WindowsSelectionWatcher.__new__(WindowsSelectionWatcher)
        watcher.gate = SelectionGate()
        watcher.gate.begin(100, 10, True, 100, (10, 10))
        watcher.gate.end(100, 100, 1.0, (40, 10))
        watcher.events = queue.SimpleQueue()
        watcher.enabled = threading.Event()
        watcher._generation = 1
        watcher.on_error = lambda message: self.fail(message)
        watcher.on_selection = lambda text: self.fail("Paused watcher read a selection")
        watcher.poll()
        self.assertIsNone(watcher.gate.pending)

    def test_events_from_before_pause_are_ignored_after_resuming(self):
        watcher = WindowsSelectionWatcher.__new__(WindowsSelectionWatcher)
        watcher.gate = SelectionGate()
        watcher.events = queue.SimpleQueue()
        watcher.events.put((1, "down", 100, 10, True, 100, (10, 10)))
        watcher.events.put((1, "up", 100, 100, 1.0, (40, 10)))
        watcher.enabled = threading.Event()
        watcher.enabled.set()
        watcher._generation = 2
        watcher.on_error = lambda message: self.fail(message)
        watcher.on_selection = lambda text: self.fail("Old gesture was used after resuming")
        watcher.poll()
        self.assertIsNone(watcher.gate.pending)

    def test_global_shortcuts_are_delivered_while_selection_watching_is_paused(self):
        watcher = WindowsSelectionWatcher.__new__(WindowsSelectionWatcher)
        watcher.gate = SelectionGate()
        watcher.events = queue.SimpleQueue()
        watcher.events.put((3, "hotkey", 1))
        watcher.events.put((3, "hotkey", 2))
        watcher.enabled = threading.Event()
        watcher._generation = 3
        calls = []
        watcher.on_hotkey = calls.append
        watcher.on_error = lambda message: self.fail(message)
        watcher.poll()
        self.assertEqual(calls, ["stop", "toggle"])

    def test_stop_discards_a_drag_already_queued(self):
        watcher = WindowsSelectionWatcher.__new__(WindowsSelectionWatcher)
        watcher.gate = SelectionGate()
        watcher.events = queue.SimpleQueue()
        watcher.events.put((3, "hotkey", 1))
        watcher.events.put((3, "down", 100, 10, True, 100, (10, 10)))
        watcher.events.put((3, "up", 100, 100, 1.0, (40, 10)))
        watcher.enabled = threading.Event()
        watcher.enabled.set()
        watcher._generation = 3
        watcher.on_hotkey = lambda action: watcher.clear_selection()
        watcher.on_error = lambda message: self.fail(message)
        watcher.on_selection = lambda text: self.fail("Stop left a selection queued")
        watcher.poll()
        self.assertIsNone(watcher.gate.pending)


if __name__ == "__main__":
    unittest.main()
