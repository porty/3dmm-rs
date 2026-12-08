#!/usr/bin/env python3
"""Tests for community.py's handling of untrusted names and zips; nothing is downloaded.
Run: python3 -m unittest scripts/community/test_community.py"""

import importlib.util
import io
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


if __name__ == "__main__":
    unittest.main()
