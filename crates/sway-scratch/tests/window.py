"""Opens a window with the given name as its app_id (Wayland) or class (X11)."""

import sys

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

GLib.set_prgname(sys.argv[1])
Gtk.init([])
Gdk.set_program_class(sys.argv[1])
Gtk.Window().show_all()
# don't linger if the test dies
GLib.timeout_add_seconds(60, Gtk.main_quit)
Gtk.main()
