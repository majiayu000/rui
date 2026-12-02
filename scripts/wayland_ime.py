#!/usr/bin/env python3
"""Drive a native Wayland IME session and read the result over AT-SPI."""

import os
import socket
import struct

from atspi_tree import Atspi, check, find_node, find_window, wait_for
from wayland_virtual_pointer import events, message, string

DISPLAY, REGISTRY, SEAT, COMPOSITOR, MANAGER, IME, SURFACE, POPUP = range(1, 9)
OBJECTS = {
    "wl_seat": SEAT,
    "wl_compositor": COMPOSITOR,
    "zwp_input_method_manager_v2": MANAGER,
}


class InputMethod:
    """A test input method using the compositor's zwp_input_method_v2."""

    def __init__(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(15)
        self.sock.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
        self.events = events(self.sock)
        self.serial = 0
        self.active = False
        self.rect = None
        self.callback = POPUP
        self.interfaces = set()
        self.sock.sendall(message(DISPLAY, 1, struct.pack("=I", REGISTRY)))
        self.sync()
        missing = OBJECTS.keys() - self.interfaces
        if missing:
            raise RuntimeError(f"Wayland globals unavailable: {', '.join(sorted(missing))}")
        self.sock.sendall(
            message(MANAGER, 0, struct.pack("=II", SEAT, IME))
            + message(COMPOSITOR, 0, struct.pack("=I", SURFACE))
            + message(IME, 4, struct.pack("=II", POPUP, SURFACE))
        )

    def sync(self):
        self.callback += 1
        self.sock.sendall(message(DISPLAY, 0, struct.pack("=I", self.callback)))
        self.receive_until(lambda obj: obj == self.callback)

    def receive_until(self, ready):
        for obj, opcode, data in self.events:
            if obj == DISPLAY and opcode == 0:
                raise RuntimeError(f"Wayland protocol error: {data!r}")
            if obj == REGISTRY and opcode == 0:  # wl_registry.global
                name, length = struct.unpack_from("=II", data)
                interface = data[8 : 8 + length - 1].decode()
                if interface in OBJECTS and interface not in self.interfaces:
                    self.sock.sendall(
                        message(
                            REGISTRY, 0,
                            struct.pack("=I", name) + string(interface)
                            + struct.pack("=II", 1, OBJECTS[interface]),
                        )
                    )
                    self.interfaces.add(interface)
            if obj == IME:
                if opcode in (0, 1):  # activate / deactivate
                    self.active = opcode == 0
                elif opcode == 5:  # done
                    self.serial += 1
                elif opcode == 6:  # unavailable
                    raise RuntimeError("the Wayland seat already has an input method")
            if obj == POPUP and opcode == 0:  # text_input_rectangle
                self.rect = struct.unpack("=iiii", data)
            if ready(obj):
                return
        raise RuntimeError("Wayland compositor disconnected")

    def update_text(self, opcode, data):
        self.sync()  # use the most recent compositor done serial
        self.sock.sendall(
            message(IME, opcode, data) + message(IME, 3, struct.pack("=I", self.serial))
        )

    def preedit(self, text):
        cursor = len(text.encode())
        self.update_text(1, string(text) + struct.pack("=ii", cursor, cursor))

    def commit(self, text):
        self.update_text(0, string(text))

    def wait_for_caret(self, matches):
        self.receive_until(
            lambda _: self.active and self.serial > 0 and self.rect and matches(self.rect)
        )
        return self.rect


def main():
    window = wait_for(
        "interaction acceptance window",
        lambda: find_window("RUI Interaction Acceptance"),
    )

    def field(name):
        return find_node(window, "entry", name)

    def value(name):
        return Atspi.Text.get_text(field(name).get_text_iface(), 0, -1)

    filter_field = wait_for("Filter entry", lambda: field("Filter"))
    ime = InputMethod()
    check(Atspi.Component.grab_focus(filter_field.get_component_iface()), "focused Filter over AT-SPI")
    start = ime.wait_for_caret(lambda rect: rect[2] > 0 and rect[3] > 1)
    print(f"initial caret rectangle {start}")
    for preedit in ("拼", "拼音"):
        ime.preedit(preedit)
        wait_for(f"preedit {preedit!r}", lambda: value("Filter") == preedit or None)
        check(True, f"AT-SPI read preedit {preedit!r} in Filter")
    ime.commit("中文")
    wait_for("committed Chinese text", lambda: value("Filter") == "中文" or None)
    check(value("Draft") == "", "committed '中文' once to Filter, leaving Draft empty")

    right = ime.wait_for_caret(lambda rect: rect[0] > start[0])
    check(Atspi.Text.set_caret_offset(field("Filter").get_text_iface(), 0), "moved caret to offset 0")
    left = ime.wait_for_caret(lambda rect: rect[0] < right[0])
    print(f"caret rectangle at end {right}, at start {left}")
    check(True, "compositor received the new IME popup anchor after caret movement")
    ime.sock.close()


if __name__ == "__main__":
    main()
