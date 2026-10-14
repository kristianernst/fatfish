#!/usr/bin/env python3
"""Synthetic GTK window for the Linux capture proof. No personal data."""

import os
import signal
import subprocess
import sys

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("GdkX11", "4.0")
from gi.repository import GdkX11, GLib, Gtk

CANARY = "pw-canary-bra280-secret"
KEY = "AKIAIOSFODNN7EXAMPLE"


class App(Gtk.Application):
    def __init__(self):
        super().__init__(application_id="org.fatfish.Fixture")

    def do_activate(self):
        win = Gtk.ApplicationWindow(application=self, title="Fixture notes")
        win.set_default_size(640, 480)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        win.set_child(box)

        bar = Gtk.Box(spacing=8)
        bar.props.accessible_role = Gtk.AccessibleRole.TOOLBAR
        save = Gtk.Button(label="Save")
        save.set_can_focus(False)
        bar.append(save)
        box.append(bar)

        self.heading = Gtk.Label(label="Release notes", xalign=0)
        box.append(self.heading)

        paragraph = Gtk.Label(label="Ships the walker.", xalign=0)
        paragraph.set_can_focus(False)
        box.append(paragraph)

        # GTK 4.14 does not export Hyperlink. The description carries the URL.
        self.link = Gtk.Label(label="the note", xalign=0)
        self.link.set_can_focus(False)
        box.append(self.link)

        close = Gtk.Button(label="Close")
        close.set_can_focus(False)
        box.append(close)

        hidden = Gtk.Entry()
        hidden.set_visibility(False)
        hidden.set_can_focus(False)
        hidden.set_text(CANARY)
        box.append(hidden)

        password = Gtk.PasswordEntry()
        password.set_can_focus(False)
        password.set_text(CANARY)
        box.append(password)

        if os.environ.get("FIXTURE") == "secret":
            view = Gtk.TextView()
            view.get_buffer().set_text(f"token {KEY} end")
            box.append(view)

        win.present()
        GLib.timeout_add(400, self.mark_active, win)

    def mark_active(self, win):
        self.heading.props.accessible_role = Gtk.AccessibleRole.HEADING
        self.link.props.accessible_role = Gtk.AccessibleRole.LINK
        self.link.update_property(
            [Gtk.AccessibleProperty.DESCRIPTION],
            ["https://example.com/note"],
        )
        surface = win.get_surface()
        path = os.environ["FIXTURE_XID"]
        # On Wayland the compositor activates the window; there is no xid.
        if not isinstance(surface, GdkX11.X11Surface):
            with open(path, "w", encoding="ascii") as handle:
                handle.write("wayland")
            return False
        xid = GdkX11.X11Surface.get_xid(surface)
        with open(path, "w", encoding="ascii") as handle:
            handle.write(str(xid))
        subprocess.check_call(
            [
                "xprop",
                "-root",
                "-f",
                "_NET_ACTIVE_WINDOW",
                "32c",
                "-set",
                "_NET_ACTIVE_WINDOW",
                str(xid),
            ]
        )
        return False


def main():
    # As a desktop app's would be, so AT-SPI names the app by its id.
    GLib.set_prgname("org.fatfish.Fixture")
    app = App()
    GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, lambda: app.quit() or False)
    raise SystemExit(app.run([sys.argv[0]]))


if __name__ == "__main__":
    main()
