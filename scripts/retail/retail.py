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
                                 (fails if retail didn't change the file)
  retail.py timing N             play scene 1 of the open movie and print when its text box
                                 changes against the 3-D picture (text-timing.3mm)
  retail.py theater MOVIE OUT     play it in the Theater, a picture every 2.5 s, one click
  retail.py paste-actor X Y DX DY
                                 the Studio's Copy Actor on (X, Y), then Paste dropped at (DX, DY)
  retail.py check MOVIE...       open each movie, play it to the end, record pictures, sound
                                 and MIDI, and with --save have retail save it; fails unless
                                 the last scene reached its last frame (--expect-refused: unless
                                 retail refused to open it)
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
import hashlib
import json
import os
import pathlib
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time
import zlib

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
WIDTH, HEIGHT = 640, 480
SEQUENCER = pathlib.Path("/proc/asound/seq/clients")  # the host's ALSA sequencer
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
            XAUTHORITY=str(self.run / "xauth"),
            # No system bus: Wine's mount manager would otherwise learn the host's disks
            # from UDisks and give them drive letters.
            DBUS_SYSTEM_BUS_ADDRESS="unix:path=/nonexistent",
            DBUS_SESSION_BUS_ADDRESS="unix:path=/nonexistent",
            WINEPREFIX=str(self.prefix),
            WINEDLLOVERRIDES="winemenubuilder.exe=d;mscoree=d;mshtml=d",
            WINEDEBUG=os.environ.get("RETAIL_WINEDEBUG", "-all"),
        )
        pid, display = self.ours("xvfb"), self.state().get("display", ":")
        if pid and owns_display(int(display[1:]), pid):
            env["DISPLAY"] = display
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

    # --- our processes ---------------------------------------------------------------
    # state.json names each process with its PID, its start time and the boot it was
    # started in. A PID is used only while all three still match, so after a reboot or
    # a PID reused by another program, nothing here signals or talks to it.

    def track(self, name, pid):
        self.save_state(**{name: [pid, start_time(pid)], "boot": boot_id()})

    def ours(self, name):
        """The PID of our process `name` if it is still that process, else None."""
        state = self.state()
        entry = state.get(name)
        if not isinstance(entry, list) or state.get("boot") != boot_id():
            return None
        pid, start = entry
        reap(pid)
        return pid if start is not None and start_time(pid) == start else None

    def display(self):
        """Our display, only while our Xvfb is still the server behind it."""
        state = self.state()
        pid = self.ours("xvfb")
        if not pid or "display" not in state or not owns_display(int(state["display"][1:]), pid):
            sys.exit("our Xvfb is not running (retail.py start)")
        return state["display"]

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
        if self.ours("xvfb"):
            return
        self.state_file.unlink(missing_ok=True)
        self.env()
        # Only clients holding this cookie may connect (no -ac).
        cookie = os.urandom(16)
        auth = self.run / "xauth"
        auth.write_bytes(xauth_entry(cookie))
        auth.chmod(0o600)
        fb = self.run / "fb"
        fb.mkdir(exist_ok=True)
        # Our own display number, well away from the desktop's, and only one nothing uses:
        # no lock file, no socket file, no abstract socket. (-displayfd is not used: an X
        # server treats another server's socket file as stale and replaces it.)
        number = next((n for n in range(64, 200) if display_free(n)), None)
        if number is None:
            sys.exit("no free X display number between 64 and 199")
        xvfb = self.spawn(
            ["Xvfb", f":{number}", "-screen", "0", f"{WIDTH}x{HEIGHT}x24", "-fbdir", fb,
             "-nolisten", "tcp", "-auth", auth], "xvfb.log")
        for _ in range(100):
            if owns_display(number, xvfb.pid) or xvfb.poll() is not None:
                break
            time.sleep(0.05)
        if not owns_display(number, xvfb.pid):
            if xvfb.poll() is None:
                xvfb.terminate()
            sys.exit("Xvfb did not start; see " + str(self.run / "xvfb.log"))
        self.save_state(display=f":{number}")
        self.track("xvfb", xvfb.pid)
        if shutil.which("pipewire") and shutil.which("wireplumber"):
            conf = self.run / "pipewire.conf"
            conf.write_text(PIPEWIRE_CONF.replace("@SOCKET@", f"{self.run}/pulse.sock"))
            self.track("pipewire", self.spawn(["pipewire", "-c", conf], "pipewire.log").pid)
            time.sleep(0.5)
            # The "policy" profile links streams and opens no hardware.
            self.track("wireplumber", self.spawn(
                ["wireplumber", "-p", "policy"], "wireplumber.log").pid)
            time.sleep(0.5)
        else:
            print("warning: no pipewire and wireplumber: no sound device", file=sys.stderr)
        seq = SEQUENCER.exists()
        if seq and not (shutil.which("aseqdump") and shutil.which("aconnect")):
            # Without the recorder Wine's MIDI mapper would pick another port of the host's
            # sequencer, perhaps the user's synthesizer.
            self.stop()
            sys.exit("the host has an ALSA sequencer but no aseqdump/aconnect (alsa-utils): "
                     "not starting, as MIDI could reach a real device")
        if seq:
            # The ALSA sequencer is the host's: Wine offers each of its writable ports as a
            # MIDI device. This one only writes the notes down; the prefix's MIDI mapper is
            # pinned to it (setup), and midi_safe() checks that Wine talks to nothing else.
            self.track("aseqdump", self.spawn(["stdbuf", "-oL", "aseqdump"], "midi.log").pid)
            time.sleep(0.3)

    def stop(self):
        if self.prefix.exists():
            # A wineserver that won't finish must not keep our other processes running.
            for cmd in (["wineserver", "-k"], ["wineserver", "-w"]):
                try:
                    subprocess.run(cmd, env=self.env(), stderr=subprocess.DEVNULL, timeout=30)
                except (subprocess.TimeoutExpired, OSError) as e:
                    print(f"warning: {cmd[0]} {cmd[1]}: {e}", file=sys.stderr)
        for name in ("game", "aseqdump", "wireplumber", "pipewire", "xvfb"):
            pid = self.ours(name)
            if pid:
                try:
                    os.kill(pid, signal.SIGTERM)
                except (ProcessLookupError, PermissionError):
                    pass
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
        self.prune_drives()
        kids = r"C:\Program Files (x86)\Microsoft Kids"
        reg = self.prefix / "drive_c/setup.reg"
        reg.write_text(SETUP_REG.replace("@KIDS@", kids.replace("\\", "\\\\")))
        self.wine("regedit", "/S", r"C:\setup.reg")
        subprocess.run(["wineserver", "-w"], env=self.env())

    def pin_midi(self):
        """The MIDI mapper's device: our recorder, every time the game starts."""
        reg = self.prefix / "drive_c/midi.reg"
        reg.write_text("Windows Registry Editor Version 5.00\n\n" + MIDIMAP_REG)
        self.wine("regedit", "/S", r"C:\midi.reg")
        subprocess.run(["wineserver", "-w"], env=self.env(), timeout=120)

    def prune_drives(self):
        """C: and the disc as D: only. Wine adds links for the host's devices when the prefix
        is updated (com1..com32, and e:: for a block device); they go each time."""
        dos = self.prefix / "dosdevices"
        for link in dos.iterdir():
            if link.name not in ("c:", "d:"):
                link.unlink()
        if not (dos / "d:").is_symlink():
            (dos / "d:").symlink_to("../../disc")

    def hide_unix_root(self):
        """Takes "/" out of the file dialogs again if a prefix update brought it back."""
        listed = "Desktop\\\\Namespace\\\\" + UNIX_FOLDER  # as system.reg writes the key
        if listed not in (self.prefix / "system.reg").read_text(errors="replace"):
            return
        reg = self.prefix / "drive_c/hide.reg"
        reg.write_text("Windows Registry Editor Version 5.00\n\n" + HIDE_UNIX_REG)
        self.wine("regedit", "/S", r"C:\hide.reg")
        subprocess.run(["wineserver", "-w"], env=self.env())

    def midi_safe(self):
        """Checks that Wine's ALSA sequencer clients send to nothing but our live aseqdump.
        The sequencer is the host's, so anything else could be the user's synthesizer: then
        the game is stopped and the check fails. Without our recorder running, any
        connection of Wine's fails it too (and so does not being able to look)."""
        if not SEQUENCER.exists():
            return True  # no sequencer: Wine has no MIDI port to reach
        rec = self.ours("aseqdump")  # None unless it is still the process we started
        try:
            text = subprocess.run(["aconnect", "-l"], stdout=subprocess.PIPE, text=True,
                                  timeout=10).stdout
        except (OSError, subprocess.TimeoutExpired):
            self.stop()
            sys.exit("can't list the sequencer's connections (aconnect): stopped")
        clients = sequencer_clients(text)
        recorder = {c for c, v in clients.items() if rec is not None and v["pid"] == rec}
        if not recorder:
            self.stop()
            sys.exit("our MIDI recorder (aseqdump) is not running: stopped")
        wine = [c for c, v in clients.items() if v["pid"] and self.in_prefix(v["pid"])]
        bad = [t for c in wine for t in clients[c]["to"] if t not in recorder]
        if bad:
            self.stop()
            sys.exit(f"Wine's MIDI went to sequencer client {bad[0]}, not our recorder: stopped")
        return True

    def in_prefix(self, pid):
        try:
            environ = pathlib.Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
        except OSError:
            return False
        return f"WINEPREFIX={self.prefix}".encode() in environ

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
        # Bring the prefix up to date now, so an update for a new Wine can't add drive and
        # port links after they are pruned, or reset the MIDI mapper while the game runs.
        self.wine("wineboot", "-u", timeout=600)
        subprocess.run(["wineserver", "-w"], env=self.env(), timeout=120)
        self.pin_midi()
        self.prune_drives()
        self.hide_unix_root()
        self.track("game", self.spawn(cmd, "game.log", cwd=self.prefix / "drive_c").pid)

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

    def windows(self, *args):
        exe = self.prefix / "drive_c/winlist.exe"
        src = HERE / "winlist.c"
        if not exe.exists() or exe.stat().st_mtime < src.stat().st_mtime:
            subprocess.run(["i686-w64-mingw32-gcc", "-Os", "-o", str(exe), str(src), "-lwinmm"],
                           check=True)
        return self.wine(r"C:\winlist.exe", *(args or ["retail"]))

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
        return self.ours("game") is not None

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
        """Saves the open movie with the Studio's Save. Returns the file and the SHA-256 of
        its bytes before and after; they are the same when retail saved nothing."""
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
        sha = lambda b: hashlib.sha256(b).hexdigest()
        return path, sha(before), sha(path.read_bytes())

    def timing(self, frames, actor, text):
        """When a text box changes against the 3-D picture while playing. Steps through
        frames 1..N of scene 1 first, keeping a checksum of two stage rectangles (x, y, w, h):
        one the actor moves through, one the text box covers. Then plays, printing what each
        shows whenever either changes: the frame whose actor picture is on screen, the frame
        whose text picture is, and the frame counter."""
        inp = self.input()
        cut = lambda f, r: zlib.crc32(b"".join(
            x[(STAGE[0] + r[0]) * 3:(STAGE[0] + r[0] + r[2]) * 3] for x in f[2][STAGE[1] + r[1]:STAGE[1] + r[1] + r[3]]))
        by_actor, by_text = {}, {}
        for k in range(1, frames + 1):
            f = self.goto(inp, 1, k)
            by_actor.setdefault(cut(f, actor), k)
            by_text.setdefault(cut(f, text), k)
        inp.click(118, 423)
        self.settle()
        inp.click(314, 436)
        inp.move(620, 10)
        t0, last, rows = time.time(), None, []
        while time.time() - t0 < frames / 6 + 2.5:
            f = self.frame()
            now = (by_actor.get(cut(f, actor)), by_text.get(cut(f, text)), self.status(f)["frame"])
            if now != last:
                rows.append({"t": round(time.time() - t0, 3), "actor of frame": now[0],
                             "text of frame": now[1], "counter": now[2]})
                last = now
            time.sleep(0.01)
        self.midi_safe()
        return rows

    def theater(self, movie, out, shots=14, click_at=5):
        """Plays MOVIE in the Theater rather than the Studio: the map (Ctrl+M), the Theater,
        "Yes" to see a movie, the Open dialog at C:\\m. Writes a picture every 2.5 s to
        OUT/NN.png and clicks the middle of the picture after `click_at` of them."""
        out = pathlib.Path(out)
        out.mkdir(parents=True, exist_ok=True)
        self.stop()
        self.start(movie)
        if self.wait_open()["state"] != "idle":
            sys.exit("not open")
        i = self.input()
        i.press("ctrl+m")
        time.sleep(4)
        i.click(318, 277)   # THEATER on the map
        time.sleep(20)
        i.click(103, 112)   # "Yes", see a movie
        time.sleep(4)
        i.click(265, 37)    # Look in: (C:)
        time.sleep(1)
        i.click(130, 90)
        time.sleep(2)
        i.click(33, 66, times=2)  # m
        time.sleep(2)
        i.click(60, 66)
        time.sleep(0.5)
        i.type(pathlib.Path(movie).stem)
        time.sleep(1.5)
        i.click(372, 282)   # OK
        i.move(620, 470)
        for k in range(shots):
            time.sleep(2.5)
            self.shot(out / f"{k:02}.png")
            if k == click_at:
                i.click(320, 240)
                i.move(620, 470)
        self.midi_safe()
        self.stop()

    def paste_actor(self, x, y, drop_x, drop_y):
        """The Studio's Copy Actor on the actor at (x, y), then Paste, dropped at (drop_x,
        drop_y): the clipboard tools of the scissors button, as a user would."""
        inp = self.input()
        inp.click(448, 436)   # cut, copy and paste tools
        time.sleep(0.5)
        inp.click(297, 380)   # copy actor
        time.sleep(1)
        inp.click(x, y)
        time.sleep(2)
        inp.click(448, 436)
        time.sleep(0.5)
        inp.click(395, 380)   # paste
        time.sleep(3)
        inp.click(drop_x, drop_y)
        time.sleep(3)
        return self.status()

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
        return Input(self.display(), self.run / "xauth")


class Input:
    """Mouse and keys through the XTEST extension of our own display."""

    def __init__(self, display, xauth):
        os.environ["XAUTHORITY"] = str(xauth)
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


def boot_id():
    return pathlib.Path("/proc/sys/kernel/random/boot_id").read_text().strip()


def start_time(pid):
    """Field 22 of /proc/PID/stat, the process's start time in clock ticks since boot."""
    try:
        stat = pathlib.Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return None
    fields = stat[stat.rindex(")") + 2:].split()
    return None if fields[0] == "Z" else int(fields[19])


def last_frame(tools, movie):
    """The last scene (from 1) and its last frame as the Studio counts it (from 1)."""
    info = json.loads(subprocess.run([tools / "mmmovie", "dump", "--json", movie],
                                     stdout=subprocess.PIPE, check=True).stdout)
    s = info["scenes"][-1]
    return len(info["scenes"]), s["last_frame"] - s["first_frame"] + 1


def display_free(n):
    if pathlib.Path(f"/tmp/.X{n}-lock").exists() or pathlib.Path(f"/tmp/.X11-unix/X{n}").exists():
        return False
    s = socket.socket(socket.AF_UNIX)
    try:
        s.connect(f"\0/tmp/.X11-unix/X{n}")
        return False
    except OSError:
        return True
    finally:
        s.close()


def owns_display(n, pid):
    """Whether display n's lock file names pid (an X server writes its PID there)."""
    try:
        return int(pathlib.Path(f"/tmp/.X{n}-lock").read_text().strip()) == pid
    except (OSError, ValueError):
        return False


def open_problems(state, expect_refused):
    """What's wrong with how `check` found a movie it started (wait_open's state). Refused
    means retail said so in a message: quitting or showing something else is not."""
    if expect_refused:
        return [] if state == "balloon" else [f"not refused with a message: {state}"]
    return [] if state == "idle" else [f"not open: {state}"]


def sequencer_clients(text):
    """`aconnect -l`'s clients: {number: {"pid": PID or None (kernel clients), "to": [client
    numbers it sends to]}}."""
    clients, me = {}, None
    for line in text.splitlines():
        if line.startswith("client "):
            me = int(line.split()[1].rstrip(":"))
            pid = line.split("pid=")[1].split("]")[0].split(",")[0] if "pid=" in line else None
            clients[me] = {"pid": int(pid) if pid else None, "to": []}
        elif "Connecting To:" in line and me is not None:
            for target in line.split(":", 1)[1].split(","):
                clients[me]["to"].append(int(target.strip().split(":")[0].split("[")[0]))
    return clients


def reap(pid):
    """Collects our own child if it has exited, so that it doesn't linger as a zombie."""
    try:
        os.waitpid(pid, os.WNOHANG)
    except (ChildProcessError, OSError):
        pass


def xauth_entry(cookie):
    """An Xauthority record for any display (FamilyWild) with an MIT-MAGIC-COOKIE-1."""
    field = lambda b: struct.pack(">H", len(b)) + b
    return struct.pack(">H", 0xFFFF) + field(b"") + field(b"") + field(b"MIT-MAGIC-COOKIE-1") + field(cookie)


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
# Wine's shell lists the host's whole file system as "/" in file dialogs (its Unix
# namespace folder); without these keys the game's Open and Save dialogs show only C: and D:.
UNIX_FOLDER = "{9D20AAE8-0625-44B0-9CA7-71889C2254D9}"
HIDE_UNIX_REG = "".join(
    f"[-HKEY_LOCAL_MACHINE\\SOFTWARE\\{node}Microsoft\\Windows\\CurrentVersion\\Explorer"
    f"\\Desktop\\Namespace\\{UNIX_FOLDER}]\n\n"
    for node in ("", "WOW6432Node\\"))

MIDIMAP_REG = """[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Multimedia\\MIDIMap]
"UseScheme"=dword:00000000
"CurrentInstrument"="aseqdump - aseqdump"
"AutoScheme"=dword:00000000
"""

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

""" + MIDIMAP_REG + """
[HKEY_CURRENT_USER\\SOFTWARE\\Wine\\Drivers]
"Audio"="pulse"
""" + "\n" + HIDE_UNIX_REG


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
    p.add_argument("--expect-refused", action="store_true", help="pass only when retail refuses it with a message")
    p.add_argument("--tools", default=str(REPO / "target/release"))
    p = sub.add_parser("compare"); p.add_argument("movie"); p.add_argument("frames", nargs="+", help="SCENE:FRAME or SCENE:A-B[/STEP], from 1")
    p.add_argument("--out", default=None); p.add_argument("--tools", default=str(REPO / "target/release"))
    p.add_argument("--content", action="append")
    p = sub.add_parser("save"); p.add_argument("out")
    p = sub.add_parser("timing"); p.add_argument("frames", type=int)
    p.add_argument("--actor", default="130,90,410,210", help="X,Y,W,H on the stage")
    p.add_argument("--text", default="20,20,100,60", help="X,Y,W,H on the stage")
    p = sub.add_parser("theater"); p.add_argument("movie"); p.add_argument("out")
    p = sub.add_parser("paste-actor"); p.add_argument("xy", nargs=4, type=int, metavar="X Y DROPX DROPY")
    p = sub.add_parser("windows"); p.add_argument("what", nargs="?", choices=["midi"])
    sub.add_parser("status"); sub.add_parser("stop"); sub.add_parser("env")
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
        failed = 0
        for m in a.movies:
            out = pathlib.Path(a.out or r.work / "out") / pathlib.Path(m).stem
            out.parent.mkdir(parents=True, exist_ok=True)
            r.stop()
            r.start(m)
            result = {"movie": pathlib.Path(m).name, "open": r.wait_open()}
            r.shot(f"{out}-open.png")
            problems = open_problems(result["open"]["state"], a.expect_refused)
            if not problems and not a.expect_refused and not a.no_play:
                r.midi_safe()
                result["play"] = r.play(out)
                r.midi_safe()
                if result["play"]["end"] != "exited":
                    r.shot(f"{out}-end.png")
                want = last_frame(pathlib.Path(a.tools), m)
                result["expected end"] = want
                reached = result["play"]["last frame by scene"]
                got = reached.get(want[0], reached.get(str(want[0])))
                if result["play"]["end"] != "idle":
                    problems.append(f"play ended {result['play']['end']}")
                if got != want[1]:
                    problems.append(f"last scene {want[0]} reached frame {got}, not {want[1]}")
            if a.save and not problems and r.status()["state"] == "idle":
                path, before, after = r.save()
                shutil.copyfile(path, f"{out}-retail.3mm")
                r.shot(f"{out}-saved.png")
                result["saved"] = {"state": r.status()["state"], "before": before, "after": after}
                if before == after:
                    problems.append("retail saved nothing")
            result["problems"] = problems
            failed += bool(problems)
            pathlib.Path(f"{out}.json").write_text(json.dumps(result, indent=1))
            print(json.dumps(result), flush=True)
        r.stop()
        if failed:
            sys.exit(f"{failed} of {len(a.movies)} failed")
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
    elif a.cmd == "timing":
        rect = lambda s: tuple(int(v) for v in s.split(","))
        for row in r.timing(a.frames, rect(a.actor), rect(a.text)):
            print(json.dumps(row))
    elif a.cmd == "theater":
        r.theater(a.movie, a.out)
    elif a.cmd == "paste-actor":
        print(json.dumps(r.paste_actor(*a.xy)))
    elif a.cmd == "save":
        path, before, after = r.save()
        shutil.copyfile(path, a.out)
        print(json.dumps({"before": before, "after": after}))
        if before == after:
            sys.exit("retail saved nothing")
    elif a.cmd == "windows":
        print(r.windows(*([a.what] if a.what else [])))
    elif a.cmd == "env":
        for k, v in r.env().items():
            print(f"export {k}='{v}'")
    elif a.cmd == "stop":
        r.stop()


if __name__ == "__main__":
    main()
