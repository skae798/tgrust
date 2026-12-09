#!/usr/bin/env python3
"""Read fictional text only from the smoke test's private native clipboard."""
import hashlib
import json
import os
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk

runtime = os.environ.get("XDG_RUNTIME_DIR", "")
if (os.environ.get("TGRUST_CLIPBOARD_TEST") != "1" or len(sys.argv) != 2
        or not runtime.startswith("/tmp/tgrust-tauri-ui.")
        or os.environ.get("HOME") != runtime + "/home"):
    raise SystemExit("Run only in the isolated fictional Tauri smoke test")

expected = sys.argv[1]
Gtk.init([])
window = Gtk.Window(title="Synthetic text clipboard probe")
window.set_default_size(240, 120)
window.add(Gtk.Label(label="Synthetic clipboard text verification"))
clipboard = window.get_clipboard(Gdk.SELECTION_CLIPBOARD)
finished = False
pending = False
passed = False


def received(_clipboard, value, *_args):
    global pending, finished, passed
    pending = False
    if finished or value is None:
        return
    passed = value == expected
    finished = True
    print(json.dumps({"matched": passed, "sha256": hashlib.sha256(value.encode()).hexdigest()}), flush=True)
    window.destroy()


def poll():
    global pending
    if finished:
        return GLib.SOURCE_REMOVE
    if window.is_active() and not pending:
        pending = True
        clipboard.request_text(received)
    return GLib.SOURCE_CONTINUE


def timeout():
    global finished
    if not finished:
        finished = True
        print(json.dumps({"matched": False, "error": "No text selection received"}), flush=True)
        window.destroy()
    return GLib.SOURCE_REMOVE


window.connect("destroy", lambda *_: Gtk.main_quit())
window.show_all()
window.present()
GLib.timeout_add(100, poll)
GLib.timeout_add_seconds(10, timeout)
Gtk.main()
raise SystemExit(0 if passed else 1)
