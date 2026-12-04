"""Exercise publication guards with synthetic bytes and a fake, offline gh CLI."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SOURCE = "1" * 40
TAG = "native-fedora45-351-" + SOURCE[:12]


class FlatpakPublication(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="tgrust-publish-")
        self.addCleanup(temporary.cleanup)
        self.case = Path(temporary.name)
        tools = self.case / "tools"
        tools.mkdir()
        folder = self.case / "bundle with spaces"
        folder.mkdir()
        self.bundle = folder / "tgrust-x86_64.flatpak"
        self.bundle.write_bytes(b"Synthetic package bytes, not a real Flatpak.\n")
        self.checksum = self.bundle.with_name(self.bundle.name + ".sha256")
        self.state = self.case / "state.json"
        self.requests = self.case / "requests.jsonl"
        self.save({
            "heads": [SOURCE],
            "release": {"tag_name": TAG, "target_commitish": SOURCE, "assets": []},
        })
        fake = tools / "gh"
        fake.write_text(f"#!{sys.executable}\n" + '''import hashlib, json, os, sys
from pathlib import Path
root = Path(os.environ["TGRUST_PUBLISH_CASE"])
state_path = root / "state.json"
state = json.loads(state_path.read_text())
args = sys.argv[1:]
with (root / "requests.jsonl").open("a") as stream:
    stream.write(json.dumps(args) + "\\n")
if args == ["api", "repos/skae798/tgrust/branches/main"]:
    head = state["heads"][0]
    if len(state["heads"]) > 1: state["heads"].pop(0)
    print(json.dumps({"commit": {"sha": head}}))
elif args == ["api", "repos/skae798/tgrust/releases/tags/native-fedora45-351-111111111111"]:
    print(json.dumps(state["release"]))
elif args[:3] == ["release", "upload", state["release"]["tag_name"]]:
    assert args[3:5] == ["--repo", "skae798/tgrust"]
    for name in args[5:]:
        path = Path(name)
        assert not any(a["name"] == path.name for a in state["release"]["assets"])
        state["release"]["assets"].append({
            "name": path.name, "size": path.stat().st_size,
            "digest": "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest(),
        })
else:
    raise SystemExit("Unexpected offline gh arguments: " + repr(args))
state_path.write_text(json.dumps(state))
''', encoding="utf-8")
        fake.chmod(0o700)
        self.env = os.environ.copy()
        for key in (
            "DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XAUTHORITY",
            "GH_TOKEN", "GITHUB_TOKEN", "SSH_AUTH_SOCK", "TG_API_ID", "TG_API_HASH",
            "LD_LIBRARY_PATH",
        ):
            self.env.pop(key, None)
        # The child cannot fall back to the real gh or contact GitHub.
        self.env.update(PATH=str(tools), GH_REPO="skae798/tgrust", TGRUST_PUBLISH_CASE=str(self.case))
        for key, name in {
            "HOME": "home", "XDG_CONFIG_HOME": "config", "XDG_DATA_HOME": "data",
            "XDG_CACHE_HOME": "cache", "XDG_STATE_HOME": "state",
        }.items():
            directory = self.case / name
            directory.mkdir()
            self.env[key] = str(directory)

    def save(self, state):
        self.state.write_text(json.dumps(state), encoding="utf-8")

    def load(self):
        return json.loads(self.state.read_text(encoding="utf-8"))

    def run_publisher(self):
        return subprocess.run([
            sys.executable, str(ROOT / "scripts/publish-flatpak.py"), str(self.bundle),
            "--source", SOURCE, "--build", "351",
        ], env=self.env, capture_output=True, text=True, timeout=10)

    def uploads(self):
        return [
            call for call in map(json.loads, self.requests.read_text().splitlines())
            if call[:2] == ["release", "upload"]
        ]

    def asset(self, path):
        return {"name": path.name, "size": path.stat().st_size,
                "digest": "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()}

    def test_uploads_and_verifies_both_assets_without_shell_splitting(self):
        result = self.run_publisher()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.uploads()), 1)
        self.assertEqual(self.uploads()[0][5:], [str(self.bundle), str(self.checksum)])
        self.assertEqual(self.load()["release"]["assets"], [self.asset(self.bundle), self.asset(self.checksum)])

    def test_unchanged_republication_is_idempotent(self):
        self.assertEqual(self.run_publisher().returncode, 0)
        before = self.load()["release"]["assets"]
        result = self.run_publisher()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.uploads()), 1)
        self.assertEqual(self.load()["release"]["assets"], before)

    def test_existing_release_can_be_completed_after_main_advances(self):
        state = self.load()
        state["heads"] = ["2" * 40]
        self.save(state)
        result = self.run_publisher()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.uploads()), 1)
        self.assertFalse(any("branches/main" in item for call in map(json.loads, self.requests.read_text().splitlines()) for item in call))

    def test_wrong_release_tag_fails_without_upload(self):
        state = self.load()
        state["release"]["tag_name"] = "a-different-release"
        self.save(state)
        self.assertNotEqual(self.run_publisher().returncode, 0)
        self.assertFalse(self.uploads())

    def test_wrong_release_source_fails_without_upload(self):
        state = self.load()
        state["release"]["target_commitish"] = "2" * 40
        self.save(state)
        self.assertNotEqual(self.run_publisher().returncode, 0)
        self.assertFalse(self.uploads())

    def test_conflicting_local_checksum_is_not_overwritten(self):
        self.checksum.write_text("Keep this existing file.\n")
        self.assertNotEqual(self.run_publisher().returncode, 0)
        self.assertEqual(self.checksum.read_text(), "Keep this existing file.\n")
        self.assertFalse(self.uploads())

    def test_conflicting_published_package_is_not_overwritten(self):
        state = self.load()
        asset = self.asset(self.bundle)
        asset["digest"] = "sha256:" + "0" * 64
        state["release"]["assets"] = [asset]
        self.save(state)
        self.assertNotEqual(self.run_publisher().returncode, 0)
        self.assertFalse(self.uploads())
        self.assertEqual(self.load()["release"]["assets"], [asset])

    def test_partial_release_only_uploads_missing_checksum(self):
        state = self.load()
        state["release"]["assets"] = [self.asset(self.bundle)]
        self.save(state)
        result = self.run_publisher()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.uploads()[0][5:], [str(self.checksum)])
        self.assertEqual(self.load()["release"]["assets"][0], self.asset(self.bundle))


if __name__ == "__main__":
    unittest.main()
