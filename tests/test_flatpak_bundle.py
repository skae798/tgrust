"""Exercise the verifier against real, SDK-free Flatpak bundle fixtures.

The tiny fixture command is never executed. Artifacts are kept in the printed
directory so a failed export or validation can be inspected without rerunning.
"""

import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

import gi

gi.require_version("Flatpak", "1.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Flatpak, GdkPixbuf, Gio

ROOT = Path(__file__).resolve().parents[1]
APP_ID = "io.github.skae798.tgrust"
VERIFIER = ROOT / "scripts/verify-flatpak-bundle.py"


class BundleVerification(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        requested = os.environ.get("TGRUST_BUNDLE_TEST_DIR")
        if requested:
            cls.artifacts = Path(requested)
            if not cls.artifacts.is_absolute():
                raise ValueError("TGRUST_BUNDLE_TEST_DIR must be absolute")
            cls.artifacts.mkdir(parents=True)  # Never reuse or clear an existing directory.
        else:
            cls.artifacts = Path(tempfile.mkdtemp(prefix="tgrust-bundle-cases.", dir="/tmp"))
        print(f"Bundle test artifacts: {cls.artifacts}", flush=True)

    def setUp(self):
        self.case = self.artifacts / self._testMethodName
        self.case.mkdir()
        self.env = os.environ.copy()
        for key in (
            "DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XAUTHORITY", "GDK_BACKEND",
            "DBUS_SESSION_BUS_ADDRESS", "DBUS_SESSION_BUS_PID", "DBUS_STARTER_ADDRESS",
            "DBUS_STARTER_BUS_TYPE", "AT_SPI_BUS_ADDRESS", "GNUPGHOME", "GPG_AGENT_INFO",
            "SSH_AUTH_SOCK", "GH_TOKEN", "GITHUB_TOKEN", "TGRUST_API_ID", "TGRUST_API_HASH",
            "TGRUST_BUILD_API_ID", "TGRUST_BUILD_API_HASH",
        ):
            self.env.pop(key, None)
        for key, folder in {
            "HOME": "home", "XDG_DATA_HOME": "data", "XDG_CONFIG_HOME": "config",
            "XDG_CACHE_HOME": "cache", "XDG_STATE_HOME": "state", "XDG_RUNTIME_DIR": "runtime",
            "FLATPAK_USER_DIR": "user-flatpak", "FLATPAK_SYSTEM_DIR": "system-flatpak",
        }.items():
            directory = self.case / folder
            directory.mkdir(mode=0o700)
            self.env[key] = str(directory)
        self.env["GIO_USE_VFS"] = "local"
        self.env["GSETTINGS_BACKEND"] = "memory"
        environment = patch.dict(os.environ, self.env, clear=True)
        environment.start()
        self.addCleanup(environment.stop)
        architecture = self.run_command("flatpak", "--default-arch")
        self.assertEqual(architecture.returncode, 0, architecture.stderr)
        self.arch = architecture.stdout.strip()
        installed = self.run_command("flatpak", "list", "--runtime", "--columns=ref")
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertEqual(
            installed.stdout.strip(), "", "Fixture environment must have no runtimes"
        )

    def run_command(self, *args):
        return subprocess.run(
            args, cwd=ROOT, env=self.env, text=True, capture_output=True, timeout=30
        )

    def bundle(self, *, catalog=True, icons=True, runtime="org.gnome.Platform", command="tgrust", app_id=APP_ID):
        build = self.case / "build"
        files = build / "files"
        (build / "export").mkdir(parents=True)
        (files / "bin").mkdir(parents=True)
        (files / f"bin/{command}").write_text("#!/bin/sh\nexit 0\n")
        (files / f"bin/{command}").chmod(0o755)
        (build / "metadata").write_text(
            f"[Application]\nname={app_id}\nruntime={runtime}/{self.arch}/51\n"
            f"sdk=org.gnome.Sdk/{self.arch}/51\ncommand={command}\n"
        )
        if catalog:
            component = ET.parse(ROOT / f"data/{app_id}.metainfo.xml").getroot()
            for size in (64, 128):
                ET.SubElement(
                    component, "icon", type="cached", width=str(size), height=str(size)
                ).text = app_id + ".png"
            collection = ET.Element("components", version="1.0", origin="flatpak")
            collection.append(component)
            xmls = files / "share/app-info/xmls"
            xmls.mkdir(parents=True)
            (xmls / f"{app_id}.xml.gz").write_bytes(gzip.compress(ET.tostring(collection)))
        if icons:
            source = GdkPixbuf.Pixbuf.new_from_file(
                str(ROOT / f"data/icons/hicolor/256x256/apps/{app_id}.png")
            )
            for size in (64, 128):
                directory = files / f"share/app-info/icons/flatpak/{size}x{size}"
                directory.mkdir(parents=True)
                image = source.scale_simple(size, size, GdkPixbuf.InterpType.BILINEAR)
                image.savev(str(directory / f"{app_id}.png"), "png", [], [])
        repo = self.case / "repo"
        exported = self.run_command(
            "flatpak", "build-export", f"--arch={self.arch}", str(repo), str(build), "master"
        )
        (self.case / "export.log").write_text(exported.stdout + exported.stderr)
        self.assertEqual(exported.returncode, 0, exported.stdout + exported.stderr)
        path = self.case / "fixture.flatpak"
        bundled = self.run_command(
            "flatpak", "build-bundle", str(repo), str(path), app_id, "master"
        )
        (self.case / "bundle.log").write_text(bundled.stdout + bundled.stderr)
        self.assertEqual(bundled.returncode, 0, bundled.stdout + bundled.stderr)
        return path

    def verify(self, *args):
        return self.run_command(sys.executable, str(VERIFIER), *map(str, args))

    def test_valid_bundle_reports_its_ref_runtime_and_file_checksum(self):
        path = self.bundle()
        result = self.verify(path)
        self.assertEqual(result.returncode, 0, result.stderr)
        receipt = json.loads(result.stdout)
        self.assertEqual(receipt["ref"], f"app/{APP_ID}/{self.arch}/master")
        self.assertEqual(receipt["runtime"], f"org.gnome.Platform/{self.arch}/51")
        self.assertEqual(receipt["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())

    def test_preview_requires_its_own_identity_and_launch_command(self):
        preview_id = APP_ID + ".preview"
        path = self.bundle(app_id=preview_id, command="tgrust-tauri")
        self.assertEqual(self.verify(path).returncode, 1)
        result = self.verify("--preview", path)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["ref"], f"app/{preview_id}/{self.arch}/master")

    def test_exported_bundle_without_catalog_is_rejected(self):
        path = self.bundle(catalog=False)
        bundle = Flatpak.BundleRef.new(Gio.File.new_for_path(str(path)))
        self.assertIsNone(bundle.get_appstream())
        result = self.verify(path)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("no AppStream catalog", result.stderr)

    def test_catalog_without_embedded_icons_is_rejected(self):
        path = self.bundle(icons=False)
        bundle = Flatpak.BundleRef.new(Gio.File.new_for_path(str(path)))
        self.assertIsNotNone(bundle.get_appstream())
        self.assertIsNone(bundle.get_icon(64))
        self.assertIsNone(bundle.get_icon(128))
        result = self.verify(path)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("no 64 px icon", result.stderr)

    def test_sdk_in_place_of_platform_is_rejected(self):
        path = self.bundle(runtime="org.gnome.Sdk")
        result = self.verify(path)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("GNOME Platform runtime", result.stderr)

    def test_wrong_command_is_rejected(self):
        path = self.bundle(command="false")
        result = self.verify(path)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("command does not launch tgrust", result.stderr)

    def test_usage_corruption_and_missing_bindings_have_clear_exit_codes(self):
        corrupt = self.case / "corrupt.flatpak"
        corrupt.write_bytes(b"Synthetic invalid bundle")
        for args, code, message in (
            ((), 2, "provide a bundle"),
            (("--check-tools", "unexpected.flatpak"), 2, "provide a bundle"),
            ((self.case / "absent.flatpak",), 1, "regular Flatpak bundle"),
            ((corrupt,), 1, "Invalid Flatpak bundle:"),
        ):
            with self.subTest(args=args):
                result = self.verify(*args)
                self.assertEqual(result.returncode, code, result.stdout + result.stderr)
                self.assertIn(message, result.stderr)
        result = self.run_command(sys.executable, "-S", str(VERIFIER), "--check-tools")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("Required:", result.stderr)


if __name__ == "__main__":
    unittest.main()
