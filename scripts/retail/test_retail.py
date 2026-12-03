#!/usr/bin/env python3
"""Tests for retail.py's safety checks, with Wine, the sequencer and the display mocked:
nothing is started. Run: python3 -m unittest scripts/retail/test_retail.py"""

import importlib.util
import pathlib
import subprocess
import tempfile
import types
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("retail", HERE / "retail.py")
retail = importlib.util.module_from_spec(spec)
spec.loader.exec_module(retail)

WINE_PID, RECORDER_PID = 4242, 5151

# A kernel client (a synthesizer, no pid), our recorder, and Wine sending to TARGET.
ACONNECT = """client 0: 'System' [type=kernel]
    0 'Timer           '
client 24: 'USB Synth' [type=kernel,card=2]
    0 'USB Synth MIDI 1'
client 128: 'aseqdump' [type=user,pid=5151]
    0 'aseqdump        '
client 129: 'WINE midi driver' [type=user,pid=4242]
    0 'WINE ALSA Output'
TARGET"""


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.r = retail.Retail(self.tmp.name)
        self.stopped = []
        self.r.in_prefix = lambda pid: pid == WINE_PID
        # The sequencer exists (any existing file will do).
        p = mock.patch.object(retail, "SEQUENCER", HERE / "retail.py")
        p.start()
        self.addCleanup(p.stop)
        self.addCleanup(self.tmp.cleanup)

    def midi_safe(self, recorder, wine_sends_to):
        target = f"\tConnecting To: {wine_sends_to}" if wine_sends_to else ""
        out = types.SimpleNamespace(stdout=ACONNECT.replace("TARGET", target))
        self.r.ours = lambda name: recorder if name == "aseqdump" else None
        self.r.stop = lambda: self.stopped.append(True)
        with mock.patch.object(retail.subprocess, "run", return_value=out):
            return self.r.midi_safe()


class MidiSafe(Base):
    def test_wine_to_our_recorder_passes(self):
        self.assertTrue(self.midi_safe(RECORDER_PID, "128:0"))
        self.assertFalse(self.stopped)

    def test_wine_to_a_synthesizer_fails(self):
        with self.assertRaises(SystemExit):
            self.midi_safe(RECORDER_PID, "24:0")
        self.assertTrue(self.stopped)

    def test_no_recorder_fails_even_for_a_kernel_client(self):
        # The old check matched a missing recorder (None) to every pid-less kernel client.
        with self.assertRaises(SystemExit):
            self.midi_safe(None, "24:0")
        self.assertTrue(self.stopped)

    def test_no_recorder_fails_without_connections_too(self):
        with self.assertRaises(SystemExit):
            self.midi_safe(None, None)

    def test_a_dead_recorder_pid_is_no_recorder(self):
        with self.assertRaises(SystemExit):
            self.midi_safe(9999, "128:0")

    def test_no_aconnect_fails(self):
        self.r.ours = lambda name: RECORDER_PID
        self.r.stop = lambda: self.stopped.append(True)
        with mock.patch.object(retail.subprocess, "run", side_effect=OSError):
            with self.assertRaises(SystemExit):
                self.r.midi_safe()

    def test_parser_reads_pids_and_targets(self):
        c = retail.sequencer_clients(ACONNECT.replace("TARGET", "\tConnecting To: 24:0, 128:0"))
        self.assertIsNone(c[24]["pid"])
        self.assertEqual(c[128]["pid"], RECORDER_PID)
        self.assertEqual(c[129]["to"], [24, 128])


class Refused(unittest.TestCase):
    def test_only_a_message_is_a_refusal(self):
        self.assertEqual(retail.open_problems("balloon", True), [])
        for state in ("exited", "other", "idle", "playing"):
            self.assertTrue(retail.open_problems(state, True), state)

    def test_open_means_idle(self):
        self.assertEqual(retail.open_problems("idle", False), [])
        self.assertTrue(retail.open_problems("balloon", False))


class StopAndStart(Base):
    def test_a_stuck_wineserver_does_not_skip_the_kills(self):
        self.r.prefix.mkdir(parents=True, exist_ok=True)
        self.r.env = lambda: {}
        pids = {"game": 11, "aseqdump": 12, "xvfb": 13}
        self.r.ours = lambda name: pids.get(name)

        def run(cmd, **kw):
            if cmd[-1] == "-w":
                raise subprocess.TimeoutExpired(cmd, 30)

        killed = []
        with mock.patch.object(retail.subprocess, "run", side_effect=run), \
                mock.patch.object(retail.os, "kill", lambda pid, sig: killed.append(pid)):
            self.r.stop()
        self.assertEqual(sorted(killed), [11, 12, 13])

    def test_start_updates_the_prefix_and_pins_midi_before_pruning(self):
        calls = []
        self.r.start_servers = lambda: None
        self.r.env = lambda: {}
        self.r.wine = lambda *cmd, **kw: calls.append(("wine",) + cmd)
        self.r.prune_drives = lambda: calls.append(("prune",))
        self.r.hide_unix_root = lambda: calls.append(("hide",))
        self.r.spawn = lambda cmd, log, **kw: calls.append(("game",)) or types.SimpleNamespace(pid=1)
        self.r.track = lambda name, pid: None
        self.r.prefix.joinpath("drive_c").mkdir(parents=True, exist_ok=True)
        with mock.patch.object(retail.subprocess, "run"):
            self.r.start()
        names = [c[1] if c[0] == "wine" else c[0] for c in calls]
        self.assertEqual(names, ["wineboot", "regedit", "prune", "hide", "game"])
        self.assertIn("-u", calls[0])
        reg = (self.r.prefix / "drive_c/midi.reg").read_text()
        self.assertIn('"CurrentInstrument"="aseqdump - aseqdump"', reg)


if __name__ == "__main__":
    unittest.main()
