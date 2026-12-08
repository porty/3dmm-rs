#!/usr/bin/env python3
"""Tests for community.py's handling of untrusted names and zips; nothing is downloaded.
Run: python3 -m unittest scripts/community/test_community.py"""

import email.message
import hashlib
import http.client
import importlib.util
import io
import subprocess
import urllib.error
import pathlib
import tempfile
import unittest
import zipfile
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("community", HERE / "community.py")
community = importlib.util.module_from_spec(spec)
spec.loader.exec_module(community)


def make_zip(path, entries, compression=zipfile.ZIP_DEFLATED):
    with zipfile.ZipFile(path, "w", compression) as z:
        for name, data in entries:
            z.writestr(name, data)


class Names(unittest.TestCase):
    def test_archive_paths(self):
        ok = community.safe_rel
        self.assertEqual(str(ok("Q/QUUX.ZIP")), "Q/QUUX.ZIP")
        for bad in ["../x.zip", "/etc/x.zip", "B/../../x.zip", "B//x.zip", "a\\b.zip",
                    "B/.hidden.zip", "-rf.zip", "", None, "B/x\n.zip", "a" * 300]:
            self.assertIsNone(ok(bad), bad)

    def test_member_names_are_flattened(self):
        f = community.safe_member_name
        self.assertEqual(f("../../etc/passwd"), "passwd")
        self.assertEqual(f("C:\\evil\\movie.3mm"), "movie.3mm")
        self.assertEqual(f("dir/Some Movie.3mm"), "Some Movie.3mm")
        self.assertEqual(f("-x.3mm"), "_x.3mm")
        self.assertIsNone(f("dir/.."))
        self.assertIsNone(f("dir/"))

    def test_items(self):
        self.assertEqual(community.parse_items("B,i,3dmmJ1"), ["3dmmB", "3dmmI1", "3dmmJ1"])
        self.assertEqual(len(community.ITEMS), 26)


class Extract(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = pathlib.Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_takes_only_movie_files_inside_dest(self):
        z = self.dir / "a.zip"
        make_zip(z, [("../../escape.3mm", b"m"), ("sub/song.WAV", b"w"), ("x.exe", b"MZ"),
                     ("readme.txt", b"t"), ("other/escape.3mm", b"n")])
        dest = self.dir / "out" / "a.zip"
        kept, skipped = community.extract(z, dest)
        self.assertEqual(sorted(kept), ["escape.3mm", "escape~2.3mm", "song.WAV"])
        self.assertEqual(sorted(p.name for p in dest.iterdir()), sorted(kept))
        self.assertFalse((self.dir / "escape.3mm").exists())
        self.assertEqual(len(skipped), 2)
        # Never into an existing directory.
        with self.assertRaises(FileExistsError):
            community.extract(z, dest)

    def test_too_many_entries(self):
        z = self.dir / "many.zip"
        make_zip(z, [(f"{i}.3mm", b"") for i in range(community.MAX_ENTRIES + 1)])
        with self.assertRaises(ValueError):
            community.extract(z, self.dir / "out")
        self.assertEqual(list(self.dir.glob("out*")) + list(self.dir.glob(".extract-*")), [])

    def test_bomb_ratio_and_total(self):
        z = self.dir / "bomb.zip"
        make_zip(z, [("big.3mm", b"\0" * (4 << 20)), ("a.3mm", b"x" * 1000), ("b.3mm", b"y" * 1000)])
        kept, skipped = community.extract(z, self.dir / "o1")
        self.assertEqual(sorted(kept), ["a.3mm", "b.3mm"])
        self.assertIn("ratio", skipped[0])
        # The total is counted on the bytes read; over it, the whole zip is refused.
        with mock.patch.object(community, "MAX_TOTAL", 1500):
            with self.assertRaises(ValueError):
                community.extract(z, self.dir / "o2")
        self.assertFalse((self.dir / "o2").exists())
        self.assertEqual(list(self.dir.glob(".extract-*")), [])

    def test_lying_sizes(self):
        # An entry whose data is larger than its header says is cut off, not trusted.
        z = self.dir / "lie.zip"
        make_zip(z, [("m.3mm", b"z" * 5000)], zipfile.ZIP_STORED)
        raw = bytearray(z.read_bytes())
        info = zipfile.ZipFile(io.BytesIO(bytes(raw))).infolist()[0]
        # Patch the central directory's uncompressed size down to 10.
        cd = raw.rfind(b"PK\x01\x02")
        raw[cd + 24:cd + 28] = (10).to_bytes(4, "little")
        z.write_bytes(bytes(raw))
        self.assertEqual(info.file_size, 5000)
        kept, skipped = community.extract(z, self.dir / "o")
        self.assertEqual(kept, [])
        self.assertTrue(skipped and "failed" in skipped[0], skipped)

    def test_zips_inside_one_level(self):
        inner = self.dir / "inner.zip"
        deeper = self.dir / "deeper.zip"
        make_zip(deeper, [("deep.3mm", b"d")])
        make_zip(inner, [("in.vmm", b"v"), ("deeper.zip", deeper.read_bytes()), ("x.dll", b"")])
        z = self.dir / "outer.zip"
        make_zip(z, [("top.3mm", b"t"), ("old/inner.zip", inner.read_bytes())])
        kept, skipped = community.extract(z, self.dir / "o")
        self.assertEqual(sorted(kept), ["inner_in.vmm", "top.3mm"])
        self.assertEqual(len(skipped), 2, skipped)  # the zip two levels down, the .dll

    @unittest.skipUnless(community.shutil.which("unzip"), "no unzip")
    def test_unzip_fallback_checks_the_crc(self):
        z = self.dir / "s.zip"
        make_zip(z, [("a & b.3mm", b"abc" * 100), ("we[ird]*.3mm", b"x")])
        info, odd = zipfile.ZipFile(z).infolist()
        with self.assertRaises(NotImplementedError):
            community.unzip_member(z, odd, io.BytesIO(), lambda n: None)
        out = io.BytesIO()
        community.unzip_member(z, info, out, lambda n: None)
        self.assertEqual(out.getvalue(), b"abc" * 100)
        info.CRC ^= 1
        with self.assertRaises(ValueError):
            community.unzip_member(z, info, io.BytesIO(), lambda n: None)

    def test_not_a_zip(self):
        z = self.dir / "junk.zip"
        z.write_bytes(b"not a zip at all")
        store = self.dir / "store"
        (store / "zips" / "3dmmA" / "A").mkdir(parents=True)
        (store / "zips" / "3dmmA" / "A" / "junk.zip").write_bytes(z.read_bytes())
        community.extract_one(store, "3dmmA", pathlib.PurePosixPath("A/junk.zip"), lambda m: None)
        dest = store / "x" / "3dmmA" / "A" / "junk.zip"
        self.assertTrue(dest.is_dir())
        self.assertEqual(list(dest.iterdir()), [])
        self.assertIn("unreadable", (dest.parent / "junk.zip.skipped").read_text())


class Robustness(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = pathlib.Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_long_names_are_shortened(self):
        self.assertEqual(len(community.safe_member_name("x" * 300 + ".3mm")), community.MAX_NAME)
        self.assertTrue(community.safe_member_name("x" * 300 + ".3mm").endswith(".3mm"))
        self.assertIsNone(community.safe_member_name("a." + "x" * 200))
        inner = self.dir / "i.zip"
        make_zip(inner, [("m" * 120 + ".3mm", b"m")])
        z = self.dir / "o.zip"
        make_zip(z, [("n" * 120 + ".zip", inner.read_bytes())])
        kept, skipped = community.extract(z, self.dir / "out")
        self.assertEqual(len(kept), 1, skipped)
        self.assertTrue(kept[0].endswith(".3mm") and len(kept[0]) <= community.MAX_NAME)

    def test_corrupt_deflate_is_skipped(self):
        z = self.dir / "c.zip"
        data = bytes(range(256)) * 400
        make_zip(z, [("bad.3mm", data), ("good.3mm", b"fine")])
        raw = bytearray(z.read_bytes())
        start = raw.find(b"bad.3mm") + len("bad.3mm")
        for k in range(start + 20, start + 120):
            raw[k] ^= 0xFF
        z.write_bytes(bytes(raw))
        kept, skipped = community.extract(z, self.dir / "out")
        self.assertEqual(kept, ["good.3mm"])
        self.assertTrue(skipped[0].startswith("failed: 'bad.3mm'"), skipped)

    def test_inner_zips_are_capped_and_their_counts_checked(self):
        inner = self.dir / "i.zip"
        make_zip(inner, [("a.3mm", b"a")])
        raw = bytearray(inner.read_bytes())
        e = raw.rfind(b"PK\x05\x06")
        raw[e + 10:e + 12] = (community.MAX_ENTRIES + 1).to_bytes(2, "little")
        big = self.dir / "b.zip"
        make_zip(big, [("b.3mm", b"b" * 500)], zipfile.ZIP_STORED)
        z = self.dir / "o.zip"
        make_zip(z, [("many.zip", bytes(raw)), ("big.zip", big.read_bytes())])
        with mock.patch.object(community, "MAX_INNER", 300):
            kept, skipped = community.extract(z, self.dir / "out")
        self.assertEqual(kept, [])
        self.assertIn("entries declared", skipped[0])
        self.assertIn("too large for a zip in a zip", skipped[1])

    def test_one_bad_zip_does_not_stop_the_run(self):
        store = self.dir / "store"
        (store / "zips" / "3dmmA" / "A").mkdir(parents=True)
        with mock.patch.object(community, "extract", side_effect=TypeError("boom")):
            community.extract_one(store, "3dmmA", pathlib.PurePosixPath("A/z.zip"), lambda m: None)
        dest = store / "x" / "3dmmA" / "A" / "z.zip"
        self.assertTrue(dest.is_dir())
        self.assertIn("TypeError: boom", (dest.parent / "z.zip.skipped").read_text())

    @unittest.skipUnless(community.shutil.which("sleep"), "no sleep")
    def test_unzip_gets_a_clean_environment_and_a_time_limit(self):
        z = self.dir / "s.zip"
        make_zip(z, [("a.3mm", b"abc")])
        info = zipfile.ZipFile(z).infolist()[0]
        seen = {}
        real = subprocess.Popen

        def popen(args, **kw):
            seen.update(kw["env"])
            return real(["sleep", "10"], stdout=subprocess.PIPE)

        with mock.patch.dict(community.os.environ, {"UNZIP": "-o", "UNZIPOPT": "-x"}), \
                mock.patch.object(community.subprocess, "Popen", popen), \
                mock.patch.object(community.shutil, "which", lambda n: "/usr/bin/unzip"), \
                mock.patch.object(community, "UNZIP_SECONDS", 0.2):
            with self.assertRaisesRegex(ValueError, "took over"):
                community.unzip_member(z, info, io.BytesIO(), lambda n: None)
        self.assertNotIn("UNZIP", seen)
        self.assertNotIn("UNZIPOPT", seen)

    def test_stores_in_a_checkout_are_ignored(self):
        repo = self.dir / "repo"
        (repo / ".git").mkdir(parents=True)
        community.prepare_store(repo / "deep" / "store")
        self.assertEqual((repo / "deep" / "store" / ".gitignore").read_text().splitlines()[-1], "*")
        outside = self.dir / "plain"
        community.prepare_store(outside)
        self.assertFalse((outside / ".gitignore").exists())

    def test_nan_delay_is_refused(self):
        with self.assertRaises(SystemExit):
            community.main(["--store", str(self.dir / "s"), "fetch", "--delay", "nan"])


class Body:
    """A response that gives DATA, then raises ERROR (or ends)."""

    def __init__(self, data, status=200, error=None):
        self.buf, self.status, self.error = io.BytesIO(data), status, error

    def read(self, n=-1):
        b = self.buf.read(n)
        if not b and self.error:
            raise self.error
        return b

    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False


class Downloads(unittest.TestCase):
    DATA = bytes(range(256)) * 64

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.store = pathlib.Path(self.tmp.name)
        self.f = community.Fetcher(self.store, 2.0, log=lambda m: None)
        self.f.wait = lambda: None
        self.md5 = hashlib.md5(self.DATA).hexdigest()
        self.sha1 = hashlib.sha1(self.DATA).hexdigest()
        self.rel = pathlib.PurePosixPath("A/a.zip")
        self.part = self.store / "zips" / "3dmmA" / "A" / "a.zip.part"

    def tearDown(self):
        self.tmp.cleanup()

    def get(self, *responses):
        calls = []
        it = iter(responses)

        def opener(url, headers=None):
            calls.append(dict(headers or {}))
            return next(it)

        with mock.patch.object(self.f, "open", opener):
            ok = self.f.download("3dmmA", self.rel, len(self.DATA), self.md5, self.sha1)
        return ok, calls

    def test_cut_off_downloads_resume(self):
        half = len(self.DATA) // 2
        ok, _ = self.get(Body(self.DATA[:half]))
        self.assertFalse(ok)
        self.assertEqual(self.part.stat().st_size, half)
        ok, _ = self.get(Body(self.DATA[half: half + half // 2], status=206,
                              error=http.client.IncompleteRead(b"")))
        self.assertFalse(ok)  # the second try was cut off too: still kept
        self.assertEqual(self.part.stat().st_size, half + half // 2)
        ok, calls = self.get(Body(self.DATA[half + half // 2:], status=206))
        self.assertTrue(ok)
        self.assertEqual(calls[0]["Range"], f"bytes={half + half // 2}-")
        self.assertEqual((self.store / "zips" / "3dmmA" / "A" / "a.zip").read_bytes(), self.DATA)

    def test_wrong_sums_at_the_right_size_are_removed(self):
        ok, _ = self.get(Body(bytes(len(self.DATA))))
        self.assertFalse(ok)
        self.assertFalse(self.part.exists())

    def test_redirects_wait_and_stay_on_the_archive(self):
        f = community.Fetcher(self.store, 2.0, log=lambda m: None)
        waits = []
        f.wait = lambda: waits.append(1)

        def redirect(to):
            h = email.message.Message()
            h["Location"] = to
            return urllib.error.HTTPError("u", 302, "Found", h, None)

        seq = iter([redirect("https://ia801.us.archive.org/x"), Body(b"ok")])

        def opener(req, timeout):
            r = next(seq)
            if isinstance(r, Exception):
                raise r
            return r

        with mock.patch.object(community.OPENER, "open", opener):
            self.assertEqual(f.open("https://archive.org/download/x").read(), b"ok")
        self.assertEqual(len(waits), 2, "each hop after the delay")
        with mock.patch.object(community.OPENER, "open",
                               mock.Mock(side_effect=redirect("http://example.com/x"))):
            with self.assertRaisesRegex(RuntimeError, "refusing a redirect"):
                f.open("https://archive.org/download/x")


if __name__ == "__main__":
    unittest.main()
