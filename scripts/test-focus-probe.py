#!/usr/bin/env python3
"""A synthetic window on the test's private display, closed by stdin or timeout."""
import sys
import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

Gtk.init([])
window = Gtk.Window(title="Synthetic focus probe")
window.set_default_size(240, 120)
window.add(Gtk.Label(label="Synthetic focus verification"))
window.connect("destroy", lambda *_: Gtk.main_quit())
window.show_all()
window.present()

def close(*_):
    window.destroy()
    return GLib.SOURCE_REMOVE

GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, close)
GLib.timeout_add_seconds(10, close)
Gtk.main()
