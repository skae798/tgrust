"""Reject invalid archived MetaInfo before dependency downloads or SDK work."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
APP_ID = "io.github.skae798.tgrust"


class MetadataPreflight(unittest.TestCase):
    script = "build-flatpak.sh"
    app_id = APP_ID

    def setUp(self):
        parser = shutil.which("appstreamcli")
        self.assertIsNotNone(parser, "Install AppStream CLI for metadata checks")
        temporary = tempfile.TemporaryDirectory(prefix="tgrust-metadata-")
        self.addCleanup(temporary.cleanup)
        self.case = Path(temporary.name)
        self.repo = self.case / "repo"
        self.repo.mkdir()
        self.env = os.environ.copy()
        for key in (
            "DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XAUTHORITY",
            "SSH_AUTH_SOCK", "GH_TOKEN", "GITHUB_TOKEN", "TG_API_ID", "TG_API_HASH",
            "TGRUST_API_ID", "TGRUST_API_HASH", "TGRUST_BUILD_API_ID", "TGRUST_BUILD_API_HASH",
        ):
            self.env.pop(key, None)
        for key, folder in {
            "HOME": "home", "XDG_CONFIG_HOME": "config", "XDG_DATA_HOME": "data",
            "XDG_CACHE_HOME": "cache", "XDG_STATE_HOME": "state",
        }.items():
            directory = self.case / folder
            directory.mkdir()
            self.env[key] = str(directory)
        self.env.update(GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
        tools = self.case / "tools"
        tools.mkdir()
        self.env["PATH"] = str(tools) + os.pathsep + self.env["PATH"]
        self.env["TGRUST_METADATA_TEST_CASE"] = str(self.case)

        def tool(name, body):
            path = tools / name
            path.write_text("#!/usr/bin/env python3\n" + body, encoding="utf-8")
            path.chmod(0o755)

        marker = "import os\nfrom pathlib import Path\np=Path(os.environ['TGRUST_METADATA_TEST_CASE'])\n"
        tool("node", "raise SystemExit(0)\n")
        tool("npm", marker + "(p/'npm-reached').touch()\n")
        tool("cargo", marker + "(p/'cargo-reached').touch()\nraise SystemExit(42)\n")
        for name in ("flatpak", "flatpak-builder"):
            tool(name, marker + "(p/'sdk-reached').touch()\nraise SystemExit(43)\n")
        tool(
            "appstreamcli",
            marker + "import sys\n"
            "if sys.argv[1:]==['compose','--help']: raise SystemExit(0)\n"
            "(p/'validator-reached').touch()\n"
            f"os.execv({parser!r}, [{parser!r}, *sys.argv[1:]])\n",
        )
        self.write(f"scripts/{self.script}", (ROOT / "scripts" / self.script).read_text())
        self.write(
            "scripts/verify-flatpak-bundle.py",
            "import sys\nassert sys.argv[1:]==['--check-tools']\n",
        )
        for path in ("Cargo.toml", "Cargo.lock", "LICENSE", "src/main.rs", "patches/fixture", "desktop/Cargo.toml", "frontend/package.json"):
            self.write(path, "Synthetic metadata preflight fixture\n")
        self.write(f"packaging/flatpak/{self.app_id}.yml", "Synthetic SDK fixture, never executed\n")
        self.command("git", "init", "--quiet", check=True)

    def write(self, path, text):
        target = self.repo / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")

    def command(self, *args, check=False):
        return subprocess.run(
            args, cwd=self.repo, env=self.env, capture_output=True, text=True,
            check=check, timeout=20,
        )

    def build(self, metadata):
        self.write(f"data/{self.app_id}.metainfo.xml", metadata)
        self.command("git", "add", ".", check=True)
        self.command(
            "git", "-c", "core.hooksPath=/dev/null", "-c", "user.name=Synthetic Fixture",
            "-c", "user.email=fixture@example.invalid", "commit", "--quiet", "-m", "Fixture",
            check=True,
        )
        return self.command("bash", f"scripts/{self.script}", str(self.case / "test.flatpak"))

    def test_invalid_archived_metadata_stops_before_downloads_and_sdk(self):
        result = self.build("<component><id></component>\n")
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((self.case / "validator-reached").exists(), result.stderr)
        self.assertFalse((self.case / "cargo-reached").exists(), result.stderr)
        self.assertFalse((self.case / "sdk-reached").exists(), result.stderr)

    def test_valid_archived_metadata_reaches_dependency_preparation(self):
        result = self.build((ROOT / f"data/{self.app_id}.metainfo.xml").read_text())
        self.assertTrue((self.case / "validator-reached").exists(), result.stderr)
        self.assertTrue((self.case / "cargo-reached").exists(), result.stderr)
        self.assertEqual(result.returncode, 42, result.stdout + result.stderr)
        self.assertFalse((self.case / "sdk-reached").exists(), result.stderr)


class TauriMetadataPreflight(MetadataPreflight):
    script = "build-tauri-flatpak.sh"
    app_id = APP_ID + ".preview"

    def test_invalid_preview_metadata_does_not_download_frontend_dependencies(self):
        result = self.build("<component><id></component>\n")
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue((self.case / "validator-reached").exists(), result.stderr)
        self.assertFalse((self.case / "npm-reached").exists())
        self.assertFalse((self.case / "sdk-reached").exists())


if __name__ == "__main__":
    unittest.main()
