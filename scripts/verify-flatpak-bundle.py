#!/usr/bin/env python3
"""Check the exported tgrust bundle without installing or launching it."""

import argparse
import configparser
import gzip
import hashlib
import io
import json
from pathlib import Path
import struct
import sys
import xml.etree.ElementTree as ET
import zlib

APP_ID = "io.github.skae798.tgrust"
MAX_CATALOG = 1024 * 1024


def load_flatpak():
    try:
        import gi

        gi.require_version("Flatpak", "1.0")
        gi.require_version("GdkPixbuf", "2.0")
        from gi.repository import Flatpak, GdkPixbuf, Gio, GLib
    except (ImportError, ValueError) as error:
        raise ValueError(
            "Required: Python 3 PyGObject, Flatpak and GdkPixbuf introspection "
            "(Fedora: python3-gobject, flatpak-libs, gdk-pixbuf2)."
        ) from error
    return Flatpak, Gio, GLib, GdkPixbuf


def verify(path, Flatpak, Gio, GLib, GdkPixbuf, preview=False):
    app_id = APP_ID + ".preview" if preview else APP_ID
    command = "tgrust-tauri" if preview else "tgrust"
    if not path.is_file():
        raise ValueError("Expected a regular Flatpak bundle file.")
    bundle = Flatpak.BundleRef.new(Gio.File.new_for_path(str(path)))
    if bundle.get_kind() != Flatpak.RefKind.APP or bundle.get_name() != app_id:
        raise ValueError("Expected a tgrust application bundle.")
    metadata = bundle.get_metadata()
    if metadata is None:
        raise ValueError("Bundle has no application metadata.")
    config = configparser.ConfigParser(interpolation=None)
    config.read_string(metadata.get_data().decode("utf-8"))
    if config.get("Application", "name", fallback=None) != app_id:
        raise ValueError("Application metadata does not identify tgrust.")
    if config.get("Application", "command", fallback=None) != command:
        raise ValueError("Bundle command does not launch tgrust.")
    runtime = config.get("Application", "runtime", fallback="")
    parts = runtime.split("/")
    if (
        len(parts) != 3
        or parts[:2] != ["org.gnome.Platform", bundle.get_arch()]
        or not parts[2]
    ):
        raise ValueError("Expected a matching GNOME Platform runtime.")

    catalog = bundle.get_appstream()
    if catalog is None:
        raise ValueError("Bundle has no AppStream catalog.")
    with gzip.GzipFile(fileobj=io.BytesIO(catalog.get_data())) as compressed:
        xml = compressed.read(MAX_CATALOG + 1)
    if len(xml) > MAX_CATALOG:
        raise ValueError("AppStream catalog exceeds 1 MiB.")
    root = ET.fromstring(xml)
    components = root.findall("component") if root.tag == "components" else [root]
    matches = [component for component in components if component.findtext("id") == app_id]
    if len(matches) != 1 or matches[0].tag != "component":
        raise ValueError("AppStream must contain exactly one tgrust component.")
    if matches[0].get("type") != "desktop-application":
        raise ValueError("AppStream component is not a desktop application.")
    if matches[0].findtext("launchable[@type='desktop-id']") != app_id + ".desktop":
        raise ValueError("AppStream desktop launchable does not match tgrust.")
    for size in (64, 128):
        icon = bundle.get_icon(size)
        if icon is None:
            raise ValueError(f"Bundle has no {size} px icon.")
        data = icon.get_data()
        if (
            not 24 <= len(data) <= 1024 * 1024
            or data[:8] != b"\x89PNG\r\n\x1a\n"
            or data[12:16] != b"IHDR"
            or struct.unpack(">II", data[16:24]) != (size, size)
        ):
            raise ValueError(f"Bundle icon is not a {size}×{size} PNG.")
        stream = Gio.MemoryInputStream.new_from_bytes(GLib.Bytes.new(data))
        image = GdkPixbuf.Pixbuf.new_from_stream(stream, None)
        if image.get_width() != size or image.get_height() != size:
            raise ValueError(f"Decoded bundle icon is not {size}×{size}.")

    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return {"ref": bundle.format_ref(), "runtime": runtime, "sha256": digest.hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path, nargs="?")
    parser.add_argument("--check-tools", action="store_true", help="check GI bindings only")
    parser.add_argument("--preview", action="store_true", help="verify the separate Tauri Preview app")
    args = parser.parse_args()
    if args.check_tools == (args.bundle is not None):
        parser.error("provide a bundle or --check-tools")
    try:
        Flatpak, Gio, GLib, GdkPixbuf = load_flatpak()
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    if args.check_tools:
        return 0
    try:
        result = verify(args.bundle, Flatpak, Gio, GLib, GdkPixbuf, args.preview)
    except (
        ValueError, OSError, EOFError, zlib.error, configparser.Error, ET.ParseError, GLib.Error
    ) as error:
        print(f"Invalid Flatpak bundle: {error}", file=sys.stderr)
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
