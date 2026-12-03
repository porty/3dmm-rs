#!/usr/bin/env python3
"""Run the retail Microsoft 3D Movie Maker under Wine, isolated from the desktop.

See docs/retail-testing.md. Needs your own disc image; nothing from it is kept in the
repository. Needs wine, Xvfb, bsdtar, libX11, libXtst, and (for sound) pipewire and
wireplumber. Only the Python standard library is used.

  retail.py setup ISO            extract the disc and install it in a private Wine prefix
  retail.py pack DIR REG         install a content pack (mmactor pack DIR --reg REG)
  retail.py start [MOVIE.3mm]    start the display, the silent sound server and the game
  retail.py status               whether a movie is open and which scene and frame are shown
  retail.py save OUT.3mm         save the open movie with the Studio's Save and copy it
  retail.py check MOVIE...       open each movie, play it to the end, record pictures, sound
                                 and MIDI, and with --save have retail save it
  retail.py compare MOVIE SCENE:FRAMES...
                                 compare frames shown in the Studio with mmmovie's
  retail.py shot OUT.png [X Y W H]
  retail.py click X Y [--right] [--double] [--shift] [--ctrl]
  retail.py drag X0 Y0 X1 Y1 ... [--ms N]
  retail.py key NAME...          X keysym names; "ctrl+s" for a combination
  retail.py type TEXT
  retail.py windows              Win32 windows and dialogs, with their text
  retail.py stop

Every command takes --work DIR (default target/retail/us, one per disc).
"""

import argparse
import array
import ctypes
import ctypes.util
import json
import os
import pathlib
import shutil
import signal
import struct
import subprocess
import sys
import time
import zlib

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
WIDTH, HEIGHT = 640, 480
STAGE = 48, 100  # the 544x306 stage's corner on the Studio's screen


class Retail:
    """One disc's work directory: disc/, prefix/, home/, run/ (sockets and state)."""

    def __init__(self, work):
        self.work = pathlib.Path(work).resolve()
        self.disc = self.work / "disc"
        self.prefix = self.work / "prefix"
        self.run = self.work / "run"
        self.state_file = self.run / "state.json"
        self.kids = self.prefix / "drive_c/Program Files (x86)/Microsoft Kids"

    # --- environment -----------------------------------------------------------------

    def env(self):
        """The environment of everything started here. It names no part of the user's
        desktop: own display, own home, own sound server, own Wine prefix."""
        keep = ("PATH", "LANG", "LC_ALL")
        env = {k: v for k, v in os.environ.items() if k in keep}
        home = self.work / "home"
        for d in (home, self.run):
            d.mkdir(parents=True, exist_ok=True)
        self.run.chmod(0o700)
        env.update(
            HOME=str(home),
            USER="retail",
            LOGNAME="retail",
            XDG_RUNTIME_DIR=str(self.run),
            XDG_DATA_HOME=str(home / ".local/share"),
            XDG_CONFIG_HOME=str(home / ".config"),
            XDG_CACHE_HOME=str(home / ".cache"),
            PULSE_SERVER=f"unix:{self.run}/pulse.sock",
            WINEPREFIX=str(self.prefix),
            WINEDLLOVERRIDES="winemenubuilder.exe=d;mscoree=d;mshtml=d",
            WINEDEBUG=os.environ.get("RETAIL_WINEDEBUG", "-all"),
        )
        state = self.state()
        if "display" in state:
            env["DISPLAY"] = state["display"]
        return env

    def state(self):
        try:
            return json.loads(self.state_file.read_text())
        except (OSError, ValueError):
            return {}

    def save_state(self, **kw):
        state = self.state()
        state.update(kw)
        self.state_file.write_text(json.dumps(state))

    def spawn(self, cmd, log, **kw):
        out = open(self.run / log, "wb")
        return subprocess.Popen(
            [str(c) for c in cmd], env=self.env(), stdin=subprocess.DEVNULL,
            stdout=out, stderr=subprocess.STDOUT, start_new_session=True, **kw)

    def wine(self, *cmd, timeout=180):
        return subprocess.run(
            ["wine", *map(str, cmd)], env=self.env(), stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=timeout, text=True,
            errors="replace").stdout

    # --- servers ---------------------------------------------------------------------

    def start_servers(self):
        state = self.state()
        if alive(state.get("xvfb")):
            return
        self.env()
        fb = self.run / "fb"
        fb.mkdir(exist_ok=True)
        r, w = os.pipe()
        # -displayfd picks a free display number, so no other display is touched.
        xvfb = self.spawn(
            ["Xvfb", "-displayfd", w, "-screen", "0", f"{WIDTH}x{HEIGHT}x24", "-fbdir", fb,
             "-nolisten", "tcp", "-ac"], "xvfb.log", pass_fds=(w,))
        os.close(w)
        number = os.read(r, 16).decode().strip()
        if not number:
            sys.exit("Xvfb did not start; see " + str(self.run / "xvfb.log"))
        pids = {"xvfb": xvfb.pid, "display": f":{number}"}
        self.save_state(**pids)
        if shutil.which("pipewire") and shutil.which("wireplumber"):
            conf = self.run / "pipewire.conf"
            conf.write_text(PIPEWIRE_CONF.replace("@SOCKET@", f"{self.run}/pulse.sock"))
            pids["pipewire"] = self.spawn(["pipewire", "-c", conf], "pipewire.log").pid
            time.sleep(0.5)
            # The "policy" profile links streams and opens no hardware.
            pids["wireplumber"] = self.spawn(
                ["wireplumber", "-p", "policy"], "wireplumber.log").pid
            time.sleep(0.5)
        else:
            print("warning: no pipewire and wireplumber: no sound device", file=sys.stderr)
        if shutil.which("aseqdump"):
            # Wine offers every ALSA sequencer client as a MIDI device and 3DMM takes the first:
            # this one, which only writes the notes down.
            pids["aseqdump"] = self.spawn(["stdbuf", "-oL", "aseqdump"], "midi.log").pid
            time.sleep(0.3)
        self.save_state(**pids)

    def stop(self):
        state = self.state()
        if self.prefix.exists():
            subprocess.run(["wineserver", "-k"], env=self.env(), stderr=subprocess.DEVNULL)
            subprocess.run(["wineserver", "-w"], env=self.env(), stderr=subprocess.DEVNULL,
                           timeout=30)
        for name in ("aseqdump", "wireplumber", "pipewire", "xvfb"):
            if alive(state.get(name)):
                os.kill(state[name], signal.SIGTERM)
        self.state_file.unlink(missing_ok=True)

    # --- installation ----------------------------------------------------------------

    def setup(self, iso):
        """What the disc's SETUP.STF installs, without its 16-bit-era setup program."""
        if not (self.disc / "3DMOVIE").exists():
            self.disc.mkdir(parents=True, exist_ok=True)
            subprocess.run(["bsdtar", "-xf", iso, "-C", str(self.disc)], check=True)
            subprocess.run(["chmod", "-R", "u+w", str(self.disc)], check=True)
        self.start_servers()
        if not (self.prefix / "system.reg").exists():
            self.wine("wineboot", "-i", timeout=600)
            subprocess.run(["wineserver", "-w"], env=self.env())
        app = self.kids / "3D Movie Maker"
        app.mkdir(parents=True, exist_ok=True)
        # The [Files] section: the program, its resources and the thumbnails. The content
        # (*.3CN) and the big .CHK files stay on the disc.
        for name in ("3DMOVIE.EXE 3DMOVIE.CHK BLDGHD.CHK HELP.CHK SHARED.CHK STUDIO.CHK ACTOR.3TH "
                     "ACTRESL.3TH BKGDS.3TH MTRL.3TH PROP.3TH SOUND.3TH TBOX.3TH").split():
            shutil.copyfile(self.disc / "3DMOVIE" / name, app / name)
        users = self.kids / "Users"
        (users / "Melanie").mkdir(parents=True, exist_ok=True)
        (users / "McZee").mkdir(exist_ok=True)
        for f in (self.disc / "SETUP").glob("*.3MM"):
            shutil.copyfile(f, users / "Melanie" / f.name)
        fonts = self.prefix / "drive_c/windows/Fonts"
        for name in ("COMIC.TTF", "COMICBD.TTF"):
            if (self.disc / "SETUP" / name).exists():
                shutil.copyfile(self.disc / "SETUP" / name, fonts / name.lower())
        # The disc as drive D:, and no drive letter for the rest of the machine.
        dos = self.prefix / "dosdevices"
        for link in dos.iterdir():
            if link.name not in ("c:",):
                link.unlink()
        (dos / "d:").symlink_to("../../disc")
        kids = r"C:\Program Files (x86)\Microsoft Kids"
        reg = self.prefix / "drive_c/setup.reg"
        reg.write_text(SETUP_REG.replace("@KIDS@", kids.replace("\\", "\\\\")))
        self.wine("regedit", "/S", r"C:\setup.reg")
        subprocess.run(["wineserver", "-w"], env=self.env())

    def install_pack(self, pack, reg):
        """What docs/import.md says to do: the pack's directory beside 3D Movie Maker's, and its
        .reg imported."""
        dest = self.kids / pathlib.Path(pack).resolve().name
        shutil.copytree(pack, dest, dirs_exist_ok=True)
        shutil.copyfile(reg, self.prefix / "drive_c/pack.reg")
        self.start_servers()
        self.wine("regedit", "/S", r"C:\pack.reg")

    # --- the game --------------------------------------------------------------------

    def start(self, movie=None, args=()):
        self.start_servers()
        cmd = ["wine", "explorer", f"/desktop=retail,{WIDTH}x{HEIGHT}",
               r"C:\Program Files (x86)\Microsoft Kids\3D Movie Maker\3DMOVIE.EXE",
               "/M", *args]  # /M: don't minimise when another window is activated
        if movie:
            # Short path without spaces: the command line parser takes the rest as it is.
            dest = self.prefix / "drive_c/m" / pathlib.Path(movie).name
            dest.parent.mkdir(exist_ok=True)
            if pathlib.Path(movie).resolve() != dest.resolve():
                shutil.copyfile(movie, dest)
            cmd.append("C:\\m\\" + dest.name)
            self.save_state(movie=dest.name)
        self.save_state(game=self.spawn(cmd, "game.log", cwd=self.prefix / "drive_c").pid)

    def frame(self):
        """The screen as (width, height, rows of RGB bytes), read from Xvfb's memory."""
        data = (self.run / "fb/Xvfb_screen0").read_bytes()
        head = struct.unpack(">25I", data[:100])
        size, width, height, stride, ncolors = head[0], head[4], head[5], head[12], head[19]
        start = size + ncolors * 12
        rows = []
        for y in range(height):
            row = data[start + y * stride:start + y * stride + width * 4]
            rgb = bytearray(width * 3)
            rgb[0::3], rgb[1::3], rgb[2::3] = row[2::4], row[1::4], row[0::4]
            rows.append(bytes(rgb))
        return width, height, rows

    def shot(self, out, crop=None):
        width, height, rows = self.frame()
        if crop:
            x, y, w, h = crop
            width, height, rows = w, h, [r[x * 3:(x + w) * 3] for r in rows[y:y + h]]
        write_png(out, width, height, rows)

    def windows(self):
        exe = self.prefix / "drive_c/winlist.exe"
        src = HERE / "winlist.c"
        if not exe.exists() or exe.stat().st_mtime < src.stat().st_mtime:
            subprocess.run(["i686-w64-mingw32-gcc", "-Os", "-o", str(exe), str(src)], check=True)
        return self.wine(r"C:\winlist.exe", "retail")

    # --- reading the Studio's screen ----------------------------------------------------

    def status(self, frame=None):
        """What the Studio shows: "idle", "playing", "balloon" (a message over the Studio) or
        "other", and the frame and scene numbers (from 1) in their boxes."""
        _, _, rows = frame or self.frame()
        px = lambda x, y: tuple(rows[y][x * 3:x * 3 + 3])
        state = "other"
        if px(308, 436) == (102, 203, 73):
            state = "idle"
        elif px(320, 436) == (171, 30, 18):
            state = "playing"
        red = bytes((236, 32, 32))
        # A message's red frame: a red column at least 60 pixels tall.
        for x in range(40, 320):
            run = 0
            for y in range(0, 480):
                run = run + 1 if rows[y][x * 3:x * 3 + 3] == red else 0
                if run >= 60:
                    return {"state": "balloon", "frame": None, "scene": None}
        return {"state": state, "frame": number(rows, 416), "scene": number(rows, 439)}

    def wait_open(self, timeout=45):
        """Waits until a movie given to `start` is open or a message says it isn't."""
        end = time.time() + timeout
        while time.time() < end:
            st = self.status()
            if st["state"] in ("idle", "balloon"):
                time.sleep(1.0)
                return self.status()
            if not self.windows_alive():
                return {"state": "exited"}
            time.sleep(0.3)
        return self.status()

    def windows_alive(self):
        return alive(self.state().get("game"))

    def settle(self, timeout=4):
        """The screen once the stage has stopped changing."""
        stage = lambda f: [r[STAGE[0] * 3:(STAGE[0] + 544) * 3] for r in f[2][STAGE[1]:STAGE[1] + 306]]
        last, same, end = self.frame(), 0, time.time() + timeout
        while same < 3 and time.time() < end:
            time.sleep(0.06)
            now = self.frame()
            same = same + 1 if stage(now) == stage(last) else 0
            last = now
        return last

    def goto(self, inp, scene, frame):
        """Steps to a scene and frame (from 1) with the Studio's buttons."""
        for _ in range(300):
            st = self.status()
            if st["state"] != "idle":
                raise SystemExit(f"the Studio is not idle: {st}")
            if st["scene"] != scene:
                x, y = (251 if (st["scene"] or 0) < scene else 138), 447
            elif st["frame"] != frame:
                at = st["frame"] or 0
                x, y = (251 if at < frame else 118 if frame == 1 else 138), 423
            else:
                return self.settle()
            inp.click(x, y)
            self.settle()
        raise SystemExit(f"scene {scene} frame {frame} not reached: {self.status()}")

    def play(self, out, timeout=240, every=1.0):
        """Plays the open movie, writing a picture every second, until it stops. Clicks the
        stage when nothing has moved for 4 seconds (a pause for a click)."""
        out = pathlib.Path(out)
        inp = self.input()
        inp.click(118, 447)  # first scene
        self.settle()
        wav, midi = self.record(out), len(self.midi())
        inp.click(314, 436)
        inp.move(620, 10)
        t0 = last_move = time.time()
        seen, frames, shots, clicks, prev, at = {}, set(), [], 0, None, None
        while time.time() - t0 < timeout:
            f = self.frame()
            st = self.status(f)
            now = time.time()
            if st["state"] == "balloon" or not self.windows_alive():
                break
            if st["state"] == "idle" and now - t0 > 1.5:
                break
            stage = b"".join(r[STAGE[0] * 3:(STAGE[0] + 544) * 3] for r in f[2][STAGE[1]:STAGE[1] + 306])
            key = zlib.crc32(stage)
            seen.setdefault(f"{st['scene']}:{st['frame']}", set()).add(key)
            frames.add((st["scene"], st["frame"]))
            if key != prev or (st["scene"], st["frame"]) != at:
                last_move, prev, at = now, key, (st["scene"], st["frame"])
            elif now - last_move > 4:
                inp.click(STAGE[0] + 272, STAGE[1] + 290)
                inp.move(620, 10)
                clicks, last_move = clicks + 1, now
            if now - t0 >= every * len(shots):
                shots.append((f[0], f[1], f[2]))
            time.sleep(0.03)
        wav.terminate()
        wav.wait()
        for k, f in enumerate(shots[:60]):
            write_png(f"{out}-{k:02}.png", *f)
        scenes = {}
        for s, n in sorted(x for x in frames if None not in x):
            scenes[s] = max(scenes.get(s, 0), n)
        end = self.status() if self.windows_alive() else {"state": "exited"}
        pathlib.Path(f"{out}-pictures.json").write_text(json.dumps({k: sorted(v) for k, v in seen.items()}))
        return {"seconds": round(time.time() - t0, 1), "pictures": len(set().union(*seen.values())),
                "clicks": clicks,
                "last frame by scene": scenes, "end": end["state"],
                "sound": loudness(pathlib.Path(f"{out}.wav")),
                "midi notes": self.midi()[midi:][:12]}

    def save(self):
        """Saves the open movie with the Studio's Save; returns the saved file."""
        inp = self.input()
        path = self.prefix / "drive_c/m" / self.state()["movie"]
        before = path.read_bytes()
        inp.click(506, 436)
        time.sleep(1.5)
        inp.click(530, 327)
        inp.move(620, 10)
        for _ in range(40):
            time.sleep(0.25)
            if path.read_bytes() != before:
                time.sleep(1.0)
                break
        return path

    def record(self, out):
        """Records what the game plays into the silent sound device, to OUT.wav."""
        wav = ["pw-record", "-P", "{ stream.capture.sink=true }", "--target", "silent",
               "--format", "s16", "--channels", "1", "--rate", "22050", f"{out}.wav"]
        proc = subprocess.Popen(wav, env=self.env(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.3)
        return proc

    def midi(self):
        """The notes the game has sent to the MIDI port so far."""
        try:
            lines = (self.run / "midi.log").read_text().splitlines()
        except OSError:
            return []
        return [int(x.split("note")[1].split(",")[0]) for x in lines if "Note on" in x]

    def compare(self, movie, frames, out, tool, content):
        """Steps the open movie to each (scene, frame) and compares the stage with our
        renderer's picture of the same frame. Frames count from 1, as the Studio shows them."""
        info = json.loads(subprocess.run(
            [tool / "mmmovie", "dump", "--json", movie], stdout=subprocess.PIPE, check=True).stdout)
        out = pathlib.Path(out)
        out.mkdir(parents=True, exist_ok=True)
        inp, results = self.input(), []
        inp.move(620, 10)  # off the stage
        for scene, frame in frames:
            shot = self.goto(inp, scene, frame)
            first = first_frame(info, scene - 1)
            ours = out / "ours"
            shutil.rmtree(ours, ignore_errors=True)
            n = str(frame - 1 + first)
            subprocess.run([tool / "mmmovie", *sum((["--content", c] for c in content), []), "render",
                            movie, "--scene", str(scene - 1), "--from", n, "--to", n, "-o", ours],
                           check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            # The last picture: a scene's first frame comes after its transition's steps.
            b = subprocess.run(["magick", sorted((ours / "frames").glob("*.png"))[-1], "-depth", "8", "rgb:-"],
                               stdout=subprocess.PIPE, check=True).stdout
            rows = [r[STAGE[0] * 3:(STAGE[0] + 544) * 3] for r in shot[2][STAGE[1]:STAGE[1] + 306]]
            a = b"".join(rows)
            name = f"s{scene}f{frame}"
            write_png(out / f"{name}-retail.png", 544, 306, rows)
            write_png(out / f"{name}-ours.png", 544, 306, [b[y * 1632:(y + 1) * 1632] for y in range(306)])
            d = difference(a, b)
            write_png(out / f"{name}-diff.png", 544, 306,
                      [bytes(255 if max(abs(a[k + c] - b[k + c]) for c in range(3)) > 1 else a[k] // 4 for k in range(y * 1632, (y + 1) * 1632, 3)
                             for _ in range(3)) for y in range(306)])
            results.append({"scene": scene, "frame": frame, **d})
            print(f"scene {scene} frame {frame:3}: {d['differ']:7.3f}% of pixels differ, "
                  f"{d['by > 32']:.3f}% by more than 32/255, mean {d['mean']:.3f}", flush=True)
        return results

    def input(self):
        return Input(self.state()["display"])


class Input:
    """Mouse and keys through the XTEST extension of our own display."""

    def __init__(self, display):
        self.x = ctypes.CDLL(ctypes.util.find_library("X11"))
        self.t = ctypes.CDLL(ctypes.util.find_library("Xtst"))
        self.x.XOpenDisplay.restype = ctypes.c_void_p
        self.x.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
        self.x.XStringToKeysym.restype = ctypes.c_ulong
        self.x.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
        self.t.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p] + [ctypes.c_int] * 3 + [ctypes.c_ulong]
        self.t.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
        self.t.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
        self.d = ctypes.c_void_p(self.x.XOpenDisplay(display.encode()))
        if not self.d:
            sys.exit("no display " + display)

    def flush(self, wait=0.05):
        self.x.XSync(self.d, 0)
        time.sleep(wait)

    def move(self, x, y, wait=0.05):
        self.t.XTestFakeMotionEvent(self.d, -1, int(x), int(y), 0)
        self.flush(wait)

    def button(self, down, n=1):
        self.t.XTestFakeButtonEvent(self.d, n, int(down), 0)
        self.flush()

    def key(self, name, down):
        sym = self.x.XStringToKeysym(name.encode())
        code = self.x.XKeysymToKeycode(self.d, sym)
        if not code:
            sys.exit("no key " + name)
        self.t.XTestFakeKeyEvent(self.d, code, int(down), 0)
        self.flush(0.03)

    def click(self, x, y, n=1, mods=(), times=1):
        self.move(x, y, 0.15)
        for m in mods:
            self.key(m, True)
        for _ in range(times):
            self.button(True, n)
            self.button(False, n)
        for m in mods:
            self.key(m, False)

    def drag(self, points, ms=50, mods=()):
        self.move(*points[0], 0.15)
        for m in mods:
            self.key(m, True)
        self.button(True)
        for p in points[1:]:
            self.move(*p, ms / 1000)
        self.button(False)
        for m in mods:
            self.key(m, False)

    def press(self, combo):
        *mods, name = combo.split("+")
        mods = [{"ctrl": "Control_L", "shift": "Shift_L", "alt": "Alt_L"}[m] for m in mods]
        for m in mods:
            self.key(m, True)
        self.key(name, True)
        self.key(name, False)
        for m in reversed(mods):
            self.key(m, False)

    def type(self, text):
        names = {" ": "space", ".": "period", "-": "minus", "\\": "backslash", ":": "colon",
                 "_": "underscore", "\n": "Return", "!": "exclam", ",": "comma"}
        for c in text:
            shift = c.isupper() or c in ":_!"
            if shift:
                self.key("Shift_L", True)
            name = names.get(c, c)
            self.key(name, True)
            self.key(name, False)
            if shift:
                self.key("Shift_L", False)


# The glyphs of the frame and scene boxes: a bit per dark pixel, column by column.
DIGITS = {
    (254, 257, 257, 257, 254): "0", (258, 511, 256): "1", (450, 289, 273, 265, 262): "2",
    (130, 273, 273, 273, 238): "3", (48, 40, 36, 34, 511, 32): "4", (191, 273, 265, 265, 241): "5",
    (248, 268, 266, 265, 240): "6", (1, 1, 449, 49, 13, 3, 1): "7", (238, 273, 273, 273, 238): "8",
    (30, 289, 161, 97, 62): "9",
}


def number(rows, top):
    """The number in the frame box (top = 416) or the scene box (439), or None."""
    text, glyph = "", []
    for x in range(58, 96):
        bits = sum(1 << k for k in range(11) if sum(rows[top + k][x * 3:x * 3 + 3]) < 200)
        if bits:
            glyph.append(bits)
        elif glyph:
            text += DIGITS.get(tuple(glyph), "?")
            glyph = []
    return int(text) if text.isdigit() else None


def first_frame(dump, scene):
    return dump["scenes"][scene]["first_frame"]


def difference(a, b):
    """Differences of 1 are left out: Wine shows some reds of 128 as 127 and 192 as 191, even in
    a background's own pixels."""
    differ = big = total = 0
    for k in range(0, len(a), 3):
        if a[k:k + 3] != b[k:k + 3]:
            d = [abs(a[k + c] - b[k + c]) for c in range(3)]
            differ += max(d) > 1
            big += max(d) > 32
            total += sum(d) / 3
    n = len(a) // 3
    return {"differ": 100 * differ / n, "by > 32": 100 * big / n, "mean": total / n}


def loudness(wav):
    """The peak of every second of a 22050 Hz mono recording, in percent of full scale."""
    try:
        data = wav.read_bytes()[44:]
    except OSError:
        return None
    s = array.array("h", data[:len(data) // 2 * 2])
    return [round(max(map(abs, s[k:k + 22050])) / 327.68) for k in range(0, len(s), 22050)]


def alive(pid):
    if not pid:
        return False
    try:
        # Reap our own children; a zombie is not alive.
        os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        pass
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def write_png(path, width, height, rows):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    raw = b"".join(b"\0" + r for r in rows)
    pathlib.Path(path).write_bytes(
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


# A PipeWire daemon with no hardware: one null sink with a clock, and PulseAudio's protocol.
PIPEWIRE_CONF = """
context.properties = { core.daemon = true core.name = pipewire-0 support.dbus = false
  default.clock.rate = 44100 default.clock.quantum = 1024 }
context.spa-libs = { audio.convert.* = audioconvert/libspa-audioconvert
  audio.adapt = audioconvert/libspa-audioconvert support.* = support/libspa-support }
context.modules = [
  { name = libpipewire-module-protocol-native }
  { name = libpipewire-module-metadata }
  { name = libpipewire-module-spa-node-factory }
  { name = libpipewire-module-client-node }
  { name = libpipewire-module-access args = { } }
  { name = libpipewire-module-adapter }
  { name = libpipewire-module-link-factory }
  { name = libpipewire-module-session-manager flags = [ ifexists nofail ] }
  { name = libpipewire-module-protocol-pulse }
]
pulse.properties = { server.address = [ "unix:@SOCKET@" ] }
context.objects = [
  { factory = adapter args = { factory.name = support.null-audio-sink node.name = silent
      media.class = Audio/Sink object.linger = true audio.position = [ FL FR ]
      monitor.channel-volumes = true priority.session = 1000 } }
]
"""

# The registry part of SETUP.STF, for a 32-bit program on 64-bit Wine. The last four values
# answer the start-up questions about MIDI, colour depth and screen size beforehand.
SETUP_REG = """Windows Registry Editor Version 5.00

[HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\Microsoft\\Microsoft Kids\\3D Movie Maker]
"InstallDirectory"="@KIDS@"
"InstallSubDir"="3D Movie Maker"
"WaveOutMsg"=dword:00000000
"MidiOutMsg"=dword:00000000

[HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\Microsoft\\Microsoft Kids\\3D Movie Maker\\Products]
"2"="3D Movie Maker/3DMovie"

[HKEY_CURRENT_USER\\SOFTWARE\\Microsoft\\Microsoft Kids\\3D Movie Maker]
"GreaterThan8bppMsg"=dword:00000000
"SwitchResolution"=dword:00000000

[HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts]
"Comic Sans MS (TrueType)"="comic.ttf"
"Comic Sans MS Bold (TrueType)"="comicbd.ttf"

[HKEY_LOCAL_MACHINE\\SOFTWARE\\Wine\\Drives]
"d:"="cdrom"

[HKEY_CURRENT_USER\\SOFTWARE\\Wine\\Drivers]
"Audio"="pulse"
"""


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--work", default=str(REPO / "target/retail/us"))
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("setup"); p.add_argument("iso")
    p = sub.add_parser("pack"); p.add_argument("dir"); p.add_argument("reg")
    p = sub.add_parser("start"); p.add_argument("movie", nargs="?"); p.add_argument("--arg", action="append", default=[])
    p = sub.add_parser("shot"); p.add_argument("out"); p.add_argument("crop", nargs="*", type=int)
    p = sub.add_parser("click"); p.add_argument("x", type=int); p.add_argument("y", type=int)
    for f in ("right", "double", "shift", "ctrl"):
        p.add_argument("--" + f, action="store_true")
    p = sub.add_parser("drag"); p.add_argument("xy", nargs="+", type=int); p.add_argument("--ms", type=int, default=50)
    p.add_argument("--shift", action="store_true"); p.add_argument("--ctrl", action="store_true")
    p = sub.add_parser("key"); p.add_argument("names", nargs="+")
    p = sub.add_parser("type"); p.add_argument("text")
    p = sub.add_parser("check"); p.add_argument("movies", nargs="+"); p.add_argument("--out", default=None)
    p.add_argument("--no-play", action="store_true")
    p.add_argument("--save", action="store_true", help="also save it in retail, as OUT/NAME-retail.3mm")
    p = sub.add_parser("compare"); p.add_argument("movie"); p.add_argument("frames", nargs="+", help="SCENE:FRAME or SCENE:A-B[/STEP], from 1")
    p.add_argument("--out", default=None); p.add_argument("--tools", default=str(REPO / "target/release"))
    p.add_argument("--content", action="append")
    p = sub.add_parser("save"); p.add_argument("out")
    sub.add_parser("status"); sub.add_parser("windows"); sub.add_parser("stop"); sub.add_parser("env")
    a = ap.parse_args()
    r = Retail(a.work)
    mods = [m for f, m in (("shift", "Shift_L"), ("ctrl", "Control_L")) if getattr(a, f, False)]
    if a.cmd == "setup":
        r.setup(a.iso)
    elif a.cmd == "pack":
        r.install_pack(a.dir, a.reg)
    elif a.cmd == "start":
        r.start(a.movie, a.arg)
    elif a.cmd == "shot":
        r.shot(a.out, a.crop or None)
    elif a.cmd == "click":
        r.input().click(a.x, a.y, 3 if a.right else 1, mods, 2 if a.double else 1)
    elif a.cmd == "drag":
        r.input().drag(list(zip(a.xy[::2], a.xy[1::2])), a.ms, mods)
    elif a.cmd == "key":
        i = r.input()
        for n in a.names:
            i.press(n)
    elif a.cmd == "type":
        r.input().type(a.text)
    elif a.cmd == "status":
        print(json.dumps(r.status()))
    elif a.cmd == "check":
        for m in a.movies:
            out = pathlib.Path(a.out or r.work / "out") / pathlib.Path(m).stem
            out.parent.mkdir(parents=True, exist_ok=True)
            r.stop()
            r.start(m)
            result = {"movie": pathlib.Path(m).name, "open": r.wait_open()}
            r.shot(f"{out}-open.png")
            if result["open"]["state"] == "idle" and not a.no_play:
                result["play"] = r.play(out)
                if result["play"]["end"] != "exited":
                    r.shot(f"{out}-end.png")
            if a.save and r.status()["state"] == "idle":
                shutil.copyfile(r.save(), f"{out}-retail.3mm")
                r.shot(f"{out}-saved.png")
                result["saved"] = r.status()["state"]
            pathlib.Path(f"{out}.json").write_text(json.dumps(result, indent=1))
            print(json.dumps(result), flush=True)
        r.stop()
    elif a.cmd == "compare":
        frames = []
        for f in a.frames:
            scene, span = f.split(":")
            span, _, step = span.partition("/")
            lo, _, hi = span.partition("-")
            frames += [(int(scene), n) for n in range(int(lo), int(hi or lo) + 1, int(step or 1))]
        r.stop()
        r.start(a.movie)
        st = r.wait_open()
        if st["state"] != "idle":
            sys.exit(f"not open: {st}")
        r.compare(a.movie, frames, a.out or r.work / "out" / (pathlib.Path(a.movie).stem + "-compare"),
                  pathlib.Path(a.tools), a.content or [r.disc / "3DMOVIE"])
        r.stop()
    elif a.cmd == "save":
        shutil.copyfile(r.save(), a.out)
    elif a.cmd == "windows":
        print(r.windows())
    elif a.cmd == "env":
        for k, v in r.env().items():
            print(f"export {k}='{v}'")
    elif a.cmd == "stop":
        r.stop()


if __name__ == "__main__":
    main()
