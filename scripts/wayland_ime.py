#!/usr/bin/env python3
"""Drive a native Wayland IME session and read the result over AT-SPI."""

import os
import re
import socket
import struct
import subprocess
import sys
from pathlib import Path

from atspi_tree import Atspi, check, find_node, find_window, wait_for
from wayland_virtual_pointer import events, message, string

DISPLAY, REGISTRY, FIRST_SYNC, SEAT, MANAGER, IME = range(1, 7)
POINTER, KEYBOARD = 1, 2
OBJECTS = {
    "wl_seat": SEAT,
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
        self.capabilities = None
        self.callback = IME
        self.globals = {}
        self.sock.sendall(
            message(DISPLAY, 1, struct.pack("=I", REGISTRY))
            + message(DISPLAY, 0, struct.pack("=I", FIRST_SYNC))
        )
        self.receive_until(lambda obj: obj == FIRST_SYNC)
        missing = OBJECTS.keys() - self.globals.keys()
        if missing:
            raise RuntimeError(f"Wayland globals unavailable: {', '.join(sorted(missing))}")
        # New client object IDs must be introduced in order, regardless of
        # how the compositor advertises globals.
        for interface, obj in OBJECTS.items():
            self.sock.sendall(
                message(
                    REGISTRY, 0,
                    struct.pack("=I", self.globals[interface]) + string(interface)
                    + struct.pack("=II", 1, obj),
                )
            )
        self.sock.sendall(message(MANAGER, 0, struct.pack("=II", SEAT, IME)))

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
                if interface in OBJECTS:
                    self.globals.setdefault(interface, name)
            if obj == SEAT and opcode == 0:  # wl_seat.capabilities
                self.capabilities = struct.unpack_from("=I", data)[0]
            if obj == IME:
                if opcode in (0, 1):  # activate / deactivate
                    self.active = opcode == 0
                elif opcode == 5:  # done
                    self.serial += 1
                elif opcode == 6:  # unavailable
                    raise RuntimeError("the Wayland seat already has an input method")
            if ready(obj):
                return
        raise RuntimeError("Wayland compositor disconnected")

    def wait_capabilities(self, expected):
        if self.capabilities != expected:
            self.receive_until(lambda _: self.capabilities == expected)
        print(f"Wayland seat capabilities {self.capabilities}")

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

def caret_rectangles(log):
    # Read incoming requests recorded by sway, in the app surface's coordinates.
    return [
        tuple(map(int, rect))
        for rect in re.findall(
            r"zwp_text_input_v3[@#]\d+\.set_cursor_rectangle\("
            r"(-?\d+), (-?\d+), (\d+), (\d+)\)",
            log.read_text(errors="replace"),
        )
    ]


def check_pointer_removal(ime, field, value, sway_log, caret_after):
    """Keep the active text-input object through a keyboard-only seat transition."""
    ime.wait_capabilities(KEYBOARD)
    with subprocess.Popen([
        sys.executable, str(Path(__file__).with_name("wayland_virtual_pointer.py"))
    ]) as pointer:
        try:
            ime.wait_capabilities(POINTER | KEYBOARD)
            before_first = len(caret_rectangles(sway_log))
            ime.commit("先")
            wait_for(
                "first IME commit with pointer attached",
                lambda: value("Filter") == "先中文" or None,
            )
            first = wait_for(
                "caret after the first IME commit",
                lambda: caret_after(lambda rect: rect[2] > 0 and rect[3] > 1, before_first),
            )
        finally:
            trace_start = sway_log.stat().st_size
            pointer.terminate()
    ime.wait_capabilities(KEYBOARD)

    def new_requests():
        with sway_log.open("rb") as log:
            log.seek(trace_start)
            return log.read()

    # This request comes from the app, so its dispatch of the capability
    # update has finished before testing the next IME event.
    wait_for(
        "application released its pointer object",
        lambda: re.search(rb"wl_pointer[@#]\d+\.release\(\)", new_requests()),
    )
    print(f"Filter after pointer removal {value('Filter')!r}")

    subprocess.run(["wtype", "-s", "100", "-k", "q"], check=True)
    wait_for("plain key after removing the pointer", lambda: value("Filter") == "先q中文" or None)
    before_erase = len(caret_rectangles(sway_log))
    subprocess.run(["wtype", "-s", "100", "-k", "BackSpace"], check=True)
    wait_for("restored the original text", lambda: value("Filter") == "先中文" or None)
    check(True, "plain keyboard input still reaches the focused field")

    destroyed = re.search(rb"zwp_text_input_v3[@#]\d+\.destroy\(\)", new_requests())
    if destroyed:
        print("the app destroyed its text-input object on pointer removal")
    else:
        wait_for(
            "BackSpace restored the caret after '先'",
            lambda: caret_after(lambda rect: rect[0] == first[0], before_erase),
        )
    # 候 and 后 can be the same width. The compositor gets a new rectangle
    # when the preedit moves the caret, but need not get a duplicate on commit.
    before_preedit = len(caret_rectangles(sway_log))
    ime.preedit("候")
    wait_for(
        "Chinese preedit after pointer removal",
        lambda: value("Filter") == "先候中文" or None,
    )
    check(True, "AT-SPI read preedit '候' at the same insertion point")
    rect = wait_for(
        "updated IME caret rectangle after pointer removal",
        lambda: caret_after(
            lambda rect: rect[0] > first[0] and rect[2] > 0 and rect[3] > 1, before_preedit,
        ),
    )
    print(f"caret rectangle after pointer removal {first} -> {rect}")
    ime.commit("后")
    wait_for("Chinese commit after pointer removal", lambda: value("Filter") == "先后中文" or None)
    check(not destroyed, "the app retained the text-input object")
    check(value("Draft") == "", "committed '先后中文' to Filter, leaving Draft empty")
    states = field("Filter").get_state_set()
    check(states.contains(Atspi.StateType.FOCUSED), "Filter is still focused")
    wait_for(
        "AT-SPI caret after the committed '先后'",
        lambda: Atspi.Text.get_caret_offset(field("Filter").get_text_iface()) == 2 or None,
    )


def main():
    sway_log = Path(sys.argv[1])

    def caret_after(predicate, since=0):
        rects = caret_rectangles(sway_log)
        return next((rect for rect in reversed(rects[since:]) if predicate(rect)), None)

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
    ime.receive_until(lambda _: ime.active and ime.serial > 0)
    start = wait_for(
        "initial caret rectangle in compositor requests",
        lambda: caret_after(lambda rect: rect[2] > 0 and rect[3] > 1),
    )
    print(f"initial caret rectangle {start}")
    # Equal-width preedit and commit do not require a duplicate cursor
    # rectangle. End preedit with a wider string so committing shorter text
    # must move the compositor's caret back.
    preedit_right = start
    for preedit in ("拼", "拼音输入"):
        before_preedit = len(caret_rectangles(sway_log))
        previous_x = preedit_right[0]
        ime.preedit(preedit)
        wait_for(f"preedit {preedit!r}", lambda: value("Filter") == preedit or None)
        preedit_right = wait_for(
            f"caret moves right after preedit {preedit!r}",
            lambda: caret_after(lambda rect: rect[0] > previous_x, before_preedit),
        )
        print(f"preedit {preedit!r} caret rectangle {preedit_right}")
    before_commit = len(caret_rectangles(sway_log))
    ime.commit("中文")
    wait_for("committed Chinese text", lambda: value("Filter") == "中文" or None)
    check(value("Draft") == "", "committed '中文' once to Filter, leaving Draft empty")
    wait_for(
        "AT-SPI caret at the end of committed text",
        lambda: Atspi.Text.get_caret_offset(field("Filter").get_text_iface()) == 2 or None,
    )

    right = wait_for(
        "caret rectangle between the start and longer preedit after commit",
        lambda: caret_after(
            lambda rect: start[0] < rect[0] < preedit_right[0], before_commit,
        ),
    )
    count = len(caret_rectangles(sway_log))
    check(Atspi.Text.set_caret_offset(field("Filter").get_text_iface(), 0), "moved caret to offset 0")
    left = wait_for(
        "new caret rectangle at the start",
        lambda: caret_after(lambda rect: rect[0] == start[0], count),
    )
    print(f"caret rectangle at end {right}, at start {left}")
    check(True, "compositor received the updated IME cursor rectangle")
    if os.environ.get("RUI_WAYLAND_IME_HOTPLUG") == "1":
        check_pointer_removal(ime, field, value, sway_log, caret_after)
    ime.sock.close()


if __name__ == "__main__":
    main()
