#!/usr/bin/env python3
"""Host side of an end-to-end run of an e2e build in the simulator (../README.md, "End-to-end").

The app (built with `../../build-ios.sh --e2e`) tells where its e2e marks are and what it left in the system
(Bridge/E2E.swift); the UI driver (UITests/E2EDriverUITests.swift, `testDrive`) touches and types. This module talks
to both: as a library (`Drive`) for scenario scripts, or one command per call:

    drive.py --udid <udid> --dir <drive dir> tap login        # the centre of mark `login`, scrolled into view
    drive.py ... tap S16-composer 0.3 0.5                     # a point of the mark (fractions of its size)
    drive.py ... wait tab-inbox 30 · gone S40 30 · marks · tapxy 200 400 · type 'два яйца'
    drive.py ... keyboard · dialogs 40 4 · shot out.png · inspect · state · quit

The drive directory is the one the UI driver was started with (TEST_RUNNER_HZ_DRIVE_DIR). Only the standard
library; run it with `python3 -I`.
"""
import argparse
import glob
import json
import os
import subprocess
import sys
import time

BUNDLE = "ru.siriusfrk.hvatit"
NOTE_MARKS = "ru.siriusfrk.hvatit.e2e.marks"
NOTE_INSPECT = "ru.siriusfrk.hvatit.e2e.inspect"


class DriveError(RuntimeError):
    pass


class Drive:
    def __init__(self, udid, drive_dir, log=print):
        self.udid = udid
        self.dir = drive_dir
        self.log = log
        self._container = None

    # ── the app's files ─────────────────────────────────────────────────────────────────────────────────────────

    def container(self):
        if self._container is None:
            out = subprocess.run(["xcrun", "simctl", "get_app_container", self.udid, BUNDLE, "data"],
                                 capture_output=True, text=True)
            if out.returncode != 0:
                raise DriveError("the app is not installed: " + out.stderr.strip())
            self._container = out.stdout.strip()
        return self._container

    def _e2e_file(self, name):
        return os.path.join(self.container(), "Library", "Caches", "hz-e2e", name)

    def _read(self, name):
        try:
            with open(self._e2e_file(name), encoding="utf-8") as f:
                return json.load(f)
        except (OSError, ValueError):
            return None

    def _post(self, note):
        subprocess.run(["xcrun", "simctl", "spawn", self.udid, "notifyutil", "-p", note], check=True,
                       capture_output=True)

    def _fresh(self, name, note, timeout):
        # Answered after the request: `at_ms` is the app's clock, which is this Mac's (a new process starts its
        # `seq` from 1 again, so the sequence alone does not tell).
        asked = int(time.time() * 1000) - 5
        deadline = time.time() + timeout
        while time.time() < deadline:
            self._post(note)
            for _ in range(20):
                time.sleep(0.1)
                doc = self._read(name)
                if doc and doc.get("at_ms", 0) >= asked:
                    return doc
        raise DriveError(f"the app did not answer {note} within {timeout} s (is it an e2e build, in front?)")

    def marks(self, timeout=10):
        """The marks of a frame drawn now: {"view": [x, y, w, h], "marks": {name: [x, y, w, h]}}."""
        return self._fresh("marks.json", NOTE_MARKS, timeout)

    def inspect(self, timeout=60):
        """What the app left in the system: its Health meals and water, its notifications."""
        return self._fresh("inspect.json", NOTE_INSPECT, timeout)

    # ── the UI driver ───────────────────────────────────────────────────────────────────────────────────────────

    def ready(self, timeout=300):
        deadline = time.time() + timeout
        while time.time() < deadline:
            if os.path.exists(os.path.join(self.dir, "ready")):
                return True
            time.sleep(0.5)
        raise DriveError(f"the UI driver is not ready in {self.dir}")

    def command(self, op, timeout=120, **args):
        numbers = [int(os.path.basename(p)[4:-5]) for p in glob.glob(os.path.join(self.dir, "cmd-*.json"))]
        n = max(numbers, default=0) + 1
        tmp = os.path.join(self.dir, f".cmd-{n}.json")
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(dict(op=op, **args), f, ensure_ascii=False)
        os.rename(tmp, os.path.join(self.dir, f"cmd-{n}.json"))
        res = os.path.join(self.dir, f"res-{n}.json")
        deadline = time.time() + timeout
        while time.time() < deadline:
            if os.path.exists(res):
                with open(res, encoding="utf-8") as f:
                    return json.load(f)
            time.sleep(0.1)
        raise DriveError(f"the UI driver did not answer «{op}» in {timeout} s")

    def tap_xy(self, x, y):
        return self.command("tap", x=x, y=y)

    def drag(self, x, y, dx, dy, seconds=0.25):
        return self.command("drag", x=x, y=y, dx=dx, dy=dy, seconds=seconds)

    def type(self, text):
        r = self.command("type", text=text, timeout=180)
        if not r.get("ok"):
            raise DriveError(f"typing failed: {r}")
        return r

    def keyboard(self):
        return self.command("keyboard")

    def dialogs(self, seconds=30, quiet=4):
        return self.command("dialogs", seconds=seconds, quiet=quiet, timeout=seconds + 60).get("taps", [])

    def state(self):
        return self.command("state")

    def quit(self):
        return self.command("quit")

    # ── marks ───────────────────────────────────────────────────────────────────────────────────────────────────

    def find(self, mark, timeout=10):
        """(bounds of `mark`, the view, every mark) once `mark` is on screen; None after `timeout`."""
        deadline = time.time() + timeout
        while True:
            m = self.marks()
            if mark in m["marks"]:
                return m["marks"][mark], m["view"], m["marks"]
            if time.time() >= deadline:
                return None
            time.sleep(0.4)

    def wait(self, mark, timeout=30):
        """The bounds of `mark` once it is on screen; DriveError naming what is there after `timeout`."""
        return self._located(mark, timeout)[0]

    def _located(self, mark, timeout):
        found = self.find(mark, timeout)
        if found is None:
            names = sorted(self.marks()["marks"])
            raise DriveError(f"no mark «{mark}» in {timeout} s; on screen: {', '.join(names)}")
        return found

    def gone(self, mark, timeout=30):
        deadline = time.time() + timeout
        while time.time() < deadline:
            if mark not in self.marks()["marks"]:
                return True
            time.sleep(0.5)
        raise DriveError(f"mark «{mark}» still on screen after {timeout} s")

    def has(self, mark):
        return mark in self.marks()["marks"]

    def tap(self, mark, fx=0.5, fy=0.5, timeout=15, scroll=True):
        """A tap at a point of `mark` (fractions of its width and height), scrolled into the view first."""
        rect, view, marks = self._located(mark, timeout)
        if scroll:
            rect = self._into_view(mark, rect, view, marks)
        x, y = rect[0] + rect[2] * fx, rect[1] + rect[3] * fy
        self.log(f"tap {mark} at {x:.0f},{y:.0f}")
        r = self.tap_xy(x, y)
        if not r.get("ok"):
            raise DriveError(f"tap {mark}: {r}")
        time.sleep(0.4)
        return r

    def scroll_to(self, mark, timeout=20):
        """Drags the content until `mark` is in the visible band; its bounds then."""
        rect, view, marks = self._located(mark, timeout)
        return self._into_view(mark, rect, view, marks)

    @staticmethod
    def _visible_band(mark, view, marks):
        """The part of the view a scrolled mark can be tapped in: below the top edge, above the bars drawn over the
        content at the bottom (the tab bar, the dock above it)."""
        top, bottom = view[1] + 4, view[1] + view[3] - 4
        if not (mark.startswith("tab-") or mark == "confirm-all"):
            for name, r in marks.items():
                if (name.startswith("tab-") or name == "confirm-all") and r[1] > view[1] + view[3] / 2:
                    bottom = min(bottom, r[1] - 4)
        return top, bottom

    def _into_view(self, mark, rect, view, marks, tries=8):
        """Drags the content until the mark's centre is in the visible band; stops when nothing moves."""
        for _ in range(tries):
            top, bottom = self._visible_band(mark, view, marks)
            cy = rect[1] + rect[3] / 2
            if top <= cy <= bottom:
                return rect
            mid_x, mid_y = view[0] + view[2] / 2, view[1] + view[3] / 2
            dy = max(-300, min(300, (top + bottom) / 2 - cy))
            self.log(f"scroll for {mark}: drag by {dy:.0f}")
            self.drag(mid_x, mid_y, 0, dy, seconds=0.3)
            time.sleep(0.8)
            found = self.find(mark, 3)
            if found is None or found[0] == rect:
                break
            rect, view, marks = found
        return rect

    # ── the screen ──────────────────────────────────────────────────────────────────────────────────────────────

    def shot(self, path):
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        subprocess.run(["xcrun", "simctl", "io", self.udid, "screenshot", path], check=True, capture_output=True)
        self.log(f"shot {path}")
        return path


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--udid", required=True)
    p.add_argument("--dir", required=True, help="the UI driver's command directory")
    p.add_argument("command")
    p.add_argument("args", nargs="*")
    a = p.parse_args()
    d = Drive(a.udid, a.dir, log=lambda s: print(s, file=sys.stderr))
    c, args = a.command, a.args
    try:
        if c == "marks":
            out = d.marks()
        elif c == "tap":
            out = d.tap(args[0], *(float(v) for v in args[1:3]))
        elif c == "tapxy":
            out = d.tap_xy(float(args[0]), float(args[1]))
        elif c == "drag":
            out = d.drag(*(float(v) for v in args[:4]))
        elif c == "wait":
            out = d.wait(args[0], float(args[1]) if len(args) > 1 else 30)
        elif c == "gone":
            out = d.gone(args[0], float(args[1]) if len(args) > 1 else 30)
        elif c == "type":
            out = d.type(" ".join(args))
        elif c == "keyboard":
            out = d.keyboard()
        elif c == "dialogs":
            out = d.dialogs(*(float(v) for v in args[:2]))
        elif c == "shot":
            out = d.shot(args[0])
        elif c == "inspect":
            out = d.inspect()
        elif c in ("state", "quit", "dump", "home", "activate"):
            out = d.command(c)
        else:
            p.error(f"unknown command {c}")
    except DriveError as e:
        print(f"drive: {e}", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(out, ensure_ascii=False, indent=1) if not isinstance(out, str) else out)


if __name__ == "__main__":
    main()
