"""Regression checks for graphical test logs that can falsely report success."""

import pathlib
import subprocess
import tempfile
import unittest


CHECKER = pathlib.Path(__file__).resolve().parents[1] / "scripts/check-ui-test-log.sh"


class UiTestLogTests(unittest.TestCase):
    def check(self, output):
        with tempfile.TemporaryDirectory(prefix="tgrust-log-fixture-") as directory:
            log = pathlib.Path(directory) / "synthetic.log"
            log.write_text(output, encoding="utf-8")
            return subprocess.run(
                ["bash", str(CHECKER), str(log)], capture_output=True, text=True, check=False
            )

    def test_completed_single_and_multiple_scenes_pass(self):
        for count in (1, 3, 86):
            with self.subTest(count=count):
                suffix = "" if count == 1 else "s"
                result = self.check(f"running {count} test{suffix}\ntest result: ok.\n")
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_background_panic_rejects_an_otherwise_successful_test_run(self):
        for panic in (
            "thread '<unnamed>' (68) panicked at src/ui/example.rs:12:9:",
            "thread 'tokio-runtime-worker' panicked at 'synthetic failure', src/example.rs:1:1",
            "fatal runtime error: failed to initiate panic",
        ):
            with self.subTest(panic=panic):
                result = self.check(
                    "running 3 tests\n" + panic + "\ntest result: ok. 3 passed; 0 failed\n"
                )
                self.assertEqual(result.returncode, 1)
                self.assertIn("Unexpected Rust panic", result.stderr)

    def test_native_critical_rejects_an_otherwise_successful_run(self):
        for diagnostic in (
            # Captured failure pattern: a close on an unpresented alert dialog.
            "(process:339): Adwaita-CRITICAL **: 04:07:57: Trying to close a dialog that's not presented",
            "(tgrust:38): Gdk-CRITICAL **: 12:00:00: synthetic invalid surface",
            "(tgrust:38): Gtk-CRITICAL **: 12:00:00: synthetic invalid widget",
            "(tgrust:38): GLib-GObject-CRITICAL **: 12:00:00: synthetic invalid object",
            "GLib-GIO-CRITICAL **: 12:00:00: synthetic invalid operation",
            "(tgrust:38): GStreamer-CRITICAL **: 12:00:00: synthetic invalid state",
        ):
            with self.subTest(diagnostic=diagnostic):
                result = self.check(
                    "running 1 test\n" + diagnostic + "\ntest result: ok. 1 passed; 0 failed\n"
                )
                self.assertEqual(result.returncode, 1)
                self.assertIn("Unexpected native critical", result.stderr)

    def test_empty_or_unmatched_selection_is_not_success(self):
        for output in ("", "running 0 tests\ntest result: ok. 0 passed\n"):
            with self.subTest(output=output):
                self.assertEqual(self.check(output).returncode, 2)

    def test_normal_native_warnings_are_not_panics(self):
        result = self.check(
            "running 2 tests\n(process:38): Gdk-WARNING: synthetic warning\n"
            "Gdk-Message: Lost connection to Wayland compositor.\n"
            "test result: ok. 2 passed\n"
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_missing_log_and_missing_argument_reject(self):
        for args in ([], ["/nonexistent-tgrust-synthetic-ui-log"]):
            with self.subTest(args=args):
                result = subprocess.run(
                    ["bash", str(CHECKER), *args], capture_output=True, text=True, check=False
                )
                self.assertEqual(result.returncode, 2)


if __name__ == "__main__":
    unittest.main()
