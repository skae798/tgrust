#!/usr/bin/env python3
"""Compare clipboard pixels to a fictional fixture on the smoke test's private display."""
import hashlib
import json
import os
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk

if os.environ.get("TGRUST_CLIPBOARD_TEST") != "1" or len(sys.argv) != 2:
    raise SystemExit("Run only from the isolated Tauri demo smoke test")

expected = GdkPixbuf.Pixbuf.new_from_file(sys.argv[1])
Gtk.init([])
window = Gtk.Window(title="Synthetic clipboard probe")
window.set_default_size(240, 120)
window.add(Gtk.Label(label="Synthetic clipboard pixel verification"))
clipboard = window.get_clipboard(Gdk.SELECTION_CLIPBOARD)
finished = False
pending = False
passed = False


def pixels(image):
    data = image.get_pixels()
    width, height = image.get_width(), image.get_height()
    channels, stride = image.get_n_channels(), image.get_rowstride()
    rgba = bytearray()
    for y in range(height):
        for x in range(width):
            offset = y * stride + x * channels
            rgba.extend(data[offset:offset + 3])
            rgba.append(data[offset + 3] if channels == 4 else 255)
    return width, height, bytes(rgba)


expected_pixels = pixels(expected)


def received(_clipboard, image, *_args):
    global pending, passed, finished
    pending = False
    if finished or image is None:
        return
    actual = pixels(image)
    passed = actual == expected_pixels
    finished = True
    print(json.dumps({"matched": passed, "width": actual[0], "height": actual[1],
                      "sha256": hashlib.sha256(actual[2]).hexdigest()}), flush=True)
    window.destroy()


def poll():
    global pending
    if finished:
        return GLib.SOURCE_REMOVE
    # Wayland exposes the current selection to the focused client.
    if window.is_active() and not pending:
        pending = True
        clipboard.request_image(received)
    return GLib.SOURCE_CONTINUE


def timeout():
    global finished
    if not finished:
        finished = True
        print(json.dumps({"matched": False, "error": "No image selection received"}), flush=True)
        window.destroy()
    return GLib.SOURCE_REMOVE


window.connect("destroy", lambda *_: Gtk.main_quit())
window.show_all()
window.present()
GLib.timeout_add(100, poll)
GLib.timeout_add_seconds(10, timeout)
Gtk.main()
raise SystemExit(0 if passed else 1)
