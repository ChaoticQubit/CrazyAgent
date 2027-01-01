"""Reads one app from outside, as a screen reader does: over the desktop's accessibility bus.

Input: the app's process id, then one question a line on standard input. Output: one line of JSON for
each. "find" gives the terminals in the app's tree, "terminals" those alone, with no look into a web
page, "fields" the words of each text field on the screen outside a web page, "heard" the events
since the last time, "line N" the line at an offset of the last terminal found, "old" the text of
that terminal by the handle already held, "grab" whether it was given the keyboard, "change" whether
it let itself be changed, and "ranges" how many parts of its text it gives for the area it covers.
"""

import json
import os
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

DEPTH_MAX = 16
CHILDREN_MAX = 200
EVENTS = (
    "object:text-changed",
    "object:text-caret-moved",
    "object:text-selection-changed",
    "object:state-changed:focused",
)

heard = []
held = []


def hear(event, *_):
    """Keeps an event a terminal sent."""
    try:
        if event.source and event.source.get_role() == Atspi.Role.TERMINAL:
            said = event.any_data if isinstance(event.any_data, str) else ""
            heard.append([event.type, event.detail1, event.detail2, said])
    except GLib.Error as error:
        print("an event of nothing:", error, file=sys.stderr)


def box(rect):
    """Gives a rectangle as four numbers."""
    return [rect.x, rect.y, rect.width, rect.height]


def described(node, path):
    """Gives all a screen reader asks of a terminal. Inputs: it and the roles above it."""
    states = node.get_state_set()
    count = Atspi.Text.get_character_count(node)
    chosen = []
    for number in range(Atspi.Text.get_n_selections(node)):
        part = Atspi.Text.get_selection(node, number)
        chosen.append([part.start_offset, part.end_offset])
    window = Atspi.CoordType.WINDOW
    widths = [
        Atspi.Text.get_character_extents(node, at, window).width for at in range(min(count, 4))
    ]
    return {
        "name": node.get_name(),
        "path": path,
        "beside": node.get_parent().get_child_count() - 1,
        "text": Atspi.Text.get_text(node, 0, -1),
        "count": count,
        "caret": Atspi.Text.get_caret_offset(node),
        "chosen": chosen,
        "box": box(Atspi.Component.get_extents(node, window)),
        "widths": widths,
        "showing": states.contains(Atspi.StateType.SHOWING),
        "focusable": states.contains(Atspi.StateType.FOCUSABLE),
        "focused": states.contains(Atspi.StateType.FOCUSED),
        "editable": states.contains(Atspi.StateType.EDITABLE),
        "interfaces": list(node.get_interfaces()),
    }


def walk(node, path, tree, found, pages, sought):
    """Goes down a tree. Inputs: a node, the roles above it, what to add to: a line for each
    node, and each one of the role sought with the roles above it, whether to go into web pages
    and that role."""
    role = node.get_role_name()
    tree.append("  " * len(path) + f"{role} {node.get_name()!r}")
    if node.get_role() == sought:
        found.append((node, path))
    if len(path) >= DEPTH_MAX or (role == "document web" and not pages):
        return
    for at in range(min(node.get_child_count(), CHILDREN_MAX)):
        child = node.get_child_at_index(at)
        if child:
            walk(child, path + [role], tree, found, pages, sought)


def seen(pid, pages, role):
    """Goes down all of the app. Inputs: its process id, whether to look into its web pages and the
    role to find. Output: the whole tree and the nodes of that role with the roles above them."""
    desktop = Atspi.get_desktop(0)
    desktop.clear_cache()
    tree, found = [], []
    for at in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(at)
        if app and app.get_process_id() == pid:
            walk(app, [], tree, found, pages, role)
    return tree, found


def fields(pid):
    """Gives the text fields on the screen outside web pages. Input: the app's process id. Output:
    the words of each."""
    _, found = seen(pid, False, Atspi.Role.TEXT)
    shown = [node for node, _ in found if node.get_state_set().contains(Atspi.StateType.SHOWING)]
    return [{"text": Atspi.Text.get_text(node, 0, -1)} for node in shown]


def find(pid, pages=True):
    """Finds the app's terminals. Inputs: its process id and whether to look into its web pages.
    Output: them and the whole tree."""
    tree, found = seen(pid, pages, Atspi.Role.TERMINAL)
    if found:
        held[:] = [found[0][0]]
    return {"terminals": [described(node, path) for node, path in found], "tree": tree}


def change():
    """Tries what would change a terminal. Output: whether any of it was let."""
    node = held[0]
    tried = [Atspi.Text.set_caret_offset(node, 0), Atspi.Text.add_selection(node, 0, 1)]
    return any(tried) or node.get_editable_text_iface() is not None or (
        node.get_action_iface() is not None
    )


def ranges():
    """Asks for the parts of the text in the terminal's own area. Output: how many came."""
    window, whole = Atspi.CoordType.WINDOW, Atspi.TextClipType.NONE
    area = box(Atspi.Component.get_extents(held[0], window))
    return len(Atspi.Text.get_bounded_ranges(held[0], *area, window, whole, whole))


def answer(question, pid):
    """Answers one question. Inputs: it and the app's process id. Output: what JSON can hold."""
    word, _, rest = question.partition(" ")
    if word == "find":
        return find(pid)
    if word == "terminals":
        return find(pid, False)["terminals"]
    if word == "fields":
        return fields(pid)
    if word == "heard":
        told = heard[:]
        heard.clear()
        return told
    if word == "line":
        line = Atspi.TextGranularity.LINE
        return Atspi.Text.get_string_at_offset(held[0], int(rest), line).content
    if word == "old":
        return Atspi.Text.get_text(held[0], 0, -1) or ""
    if word == "grab":
        return Atspi.Component.grab_focus(held[0])
    if word == "change":
        return change()
    if word == "ranges":
        return ranges()
    raise ValueError(question)


def main():
    """Answers questions until standard input ends."""
    pid = int(sys.argv[1])
    Atspi.init()
    Atspi.set_timeout(5000, 15000)
    listener = Atspi.EventListener.new(hear)
    for event in EVENTS:
        listener.register(event)
    loop = GLib.MainLoop()
    rest = [b""]

    def asked(source, condition):
        """Reads what came and answers each whole line of it."""
        came = os.read(source, 4096)
        if not came:
            loop.quit()
            return False
        *lines, rest[0] = (rest[0] + came).split(b"\n")
        for line in lines:
            try:
                said = {"answer": answer(line.decode(), pid)}
            except (GLib.Error, IndexError, AttributeError) as error:
                said = {"error": str(error)}
            print(json.dumps(said), flush=True)
        return True

    GLib.io_add_watch(0, GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, asked)
    loop.run()


main()
