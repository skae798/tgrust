"""Reject unsafe/mismatched installed-Preview checks before touching a bundle."""

from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class InstalledPreviewPreflight(unittest.TestCase):
    def rejected(self, arguments, expected):
        with tempfile.TemporaryDirectory(prefix="tgrust-installed-cli-") as case:
            marker = Path(case) / "called"
            for name in ("flatpak", "bwrap", "python3"):
                tool = Path(case) / name
                tool.write_text(f'#!/bin/sh\nprintf called >> "{marker}"\nexit 99\n')
                tool.chmod(0o700)
            env = os.environ.copy()
            env["PATH"] = case + os.pathsep + env["PATH"]
            result = subprocess.run(
                ["bash", str(ROOT / "scripts/test-installed-flatpak.sh"), *arguments],
                env=env, capture_output=True, text=True, timeout=10, check=False,
            )
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(expected, result.stderr)
            self.assertFalse(marker.exists(), "preflight must precede install/sandbox work")

    def test_ipc_cannot_target_the_legacy_application(self):
        self.rejected(["--ipc-wayland", "fictional.flatpak", "0123456789ab"], "require --preview")

    def test_ipc_requires_verifiable_source_provenance(self):
        self.rejected(["--preview", "--ipc-wayland", "fictional.flatpak"], "require the expected source")
        self.rejected(["--preview", "--ipc-wayland", "fictional.flatpak", "main"], "12–40")

    def test_unknown_test_option_cannot_fall_through_to_install(self):
        self.rejected(["--ipc-x11", "fictional.flatpak"], "Usage:")
