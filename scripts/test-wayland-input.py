#!/usr/bin/env python3
"""Provide real virtual input only to the compositor owned by test-tauri.sh."""
import os
from pathlib import Path
import signal
import sys
import time
from gi.repository import Gio, GLib

compositor_pid = int(sys.argv[1])
profile = Path(sys.argv[2]).resolve()
if (not str(profile).startswith('/tmp/tgrust-tauri-ui.') or profile.stat().st_uid != os.getuid()
        or Path(os.environ['XDG_RUNTIME_DIR']).resolve() != profile
        or os.environ.get('WAYLAND_DISPLAY') != 'tgrust-tauri-test'):
    raise SystemExit('Refusing input outside the private test display')
command = Path(f'/proc/{compositor_pid}/cmdline').read_bytes().split(b'\0')
if b'--headless' not in command or b'--wayland-display=tgrust-tauri-test' not in command:
    raise SystemExit('Refusing input to an unrelated compositor')
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
service = 'org.gnome.Mutter.RemoteDesktop'
# The Wayland socket is published before Mutter necessarily owns this name.
# Wait only on the private bus, then retain the exact compositor PID check.
deadline = time.monotonic() + 5
while not bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
        'org.freedesktop.DBus', 'NameHasOwner', GLib.Variant('(s)', (service,)),
        None, Gio.DBusCallFlags.NONE, 1000, None).unpack()[0]:
    if time.monotonic() >= deadline or not Path(f'/proc/{compositor_pid}').exists():
        raise SystemExit('Private compositor input service did not become ready')
    time.sleep(0.05)
owner_pid = bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
    'org.freedesktop.DBus', 'GetConnectionUnixProcessID', GLib.Variant('(s)', (service,)),
    None, Gio.DBusCallFlags.NONE, 5000, None).unpack()[0]
if owner_pid != compositor_pid:
    raise SystemExit('Private bus compositor ownership mismatch')

def call(path, interface, method, args=None):
    return bus.call_sync(service, path, interface, method, args, None,
                         Gio.DBusCallFlags.NONE, 5000, None)

path = call('/org/gnome/Mutter/RemoteDesktop', service, 'CreateSession').unpack()[0]
interface = service + '.Session'
call(path, interface, 'Start')
# Both devices are created before any app is launched. No key remains pressed.
call(path, interface, 'NotifyKeyboardKeysym', GLib.Variant('(ub)', (0xFFE1, True)))
call(path, interface, 'NotifyKeyboardKeysym', GLib.Variant('(ub)', (0xFFE1, False)))
call(path, interface, 'NotifyPointerMotionRelative', GLib.Variant('(dd)', (0.0, 0.0)))
loop = GLib.MainLoop()

def stop():
    try:
        call(path, interface, 'Stop')
    except GLib.Error:
        pass
    loop.quit()
    return GLib.SOURCE_REMOVE

GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, stop)
GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGINT, stop)
GLib.timeout_add_seconds(180, stop)
print('Private Wayland input ready', flush=True)
loop.run()
