#!/usr/bin/env python3
"""What scripts/serve-local.py serves, and what it refuses (made-up files, loopback only).

    python3 -m unittest scripts/test_serve_local.py
"""

import importlib.util
import json
import os
import pathlib
import socket
import tempfile
import threading
import unittest

spec = importlib.util.spec_from_file_location(
    "serve_local", pathlib.Path(__file__).with_name("serve-local.py")
)
serve_local = importlib.util.module_from_spec(spec)
spec.loader.exec_module(serve_local)

ODD = "50% off #1? it's \"new\" & é.3mm"


def write(path, data=b"x"):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


class ServeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        top = pathlib.Path(cls.tmp.name)
        site, movies = top / "site", top / "store/movies"
        write(site / "player/index.html", b"<html><script>1</script><script>2</script>")
        write(site / "player/app.js", b"js")
        write(site / "player/app_bg.wasm", b"\0asm")
        write(site / "data/content/files.tsv", b"a.3cn\t1\n")
        write(site / "data/movies/left-over.3mm", b"old")
        write(site / "secret.txt", b"secret")
        write(site / "player/.hidden", b"secret")
        write(movies / "A/one.zip/First.3mm", b"first")
        write(movies / "A" / ODD, b"odd")
        write(movies / "A/broken.VMM", b"broken")
        write(movies / "A/notes.txt", b"secret")
        write(movies / "A/.hidden.3mm", b"secret")
        write(movies / ".git/x.3mm", b"secret")
        write(top / "store/outside.3mm", b"secret")
        write(movies / "later.3mm", b"later")
        cls.bytes_name = b"\xff\xfe.3mm"
        try:
            (pathlib.Path(os.fsdecode(os.fsencode(movies) + b"/" + cls.bytes_name))).write_bytes(b"raw")
        except OSError:  # a file system of UTF-8 names only
            cls.bytes_name = None
        cls.links = hasattr(os, "symlink")
        if cls.links:
            os.symlink(top / "store/outside.3mm", movies / "link.3mm")
            os.symlink(top / "store", movies / "linked")
            os.symlink(top / "store/outside.3mm", site / "player/link.js")
        index = [
            {"key": "A/broken.VMM", "decode": "invalid data"},
            {"key": "A/one.zip/First.3mm", "decode": "ok", "load": "ok"},
            {"key": "later.3mm"},
            {"key": f"A/{ODD}", "load": "ok", "missing_products": [{"sid": 9}]},
        ]
        write(top / "store/index.json", json.dumps(index).encode())
        cls.movies, cls.top = movies, top
        cls.site = serve_local.Site(site, [("My Club", movies)])
        cls.server = serve_local.Server(("127.0.0.1", 0), cls.site, private_only=True)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.tmp.cleanup()

    def ask(self, target, method="GET", host="127.0.0.1", more=""):
        """Status, headers (lower-case names) and body of a request sent as it is."""
        if isinstance(target, str):
            target = target.encode("latin-1")
        with socket.create_connection(self.server.server_address[:2], timeout=10) as s:
            head = f" HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{more}\r\n"
            s.sendall(method.encode() + b" " + target + head.encode())
            data = b""
            while chunk := s.recv(65536):
                data += chunk
        head, _, body = data.partition(b"\r\n\r\n")
        lines = head.decode("latin-1").split("\r\n")
        headers = {k.lower(): v for k, _, v in (line.partition(": ") for line in lines[1:])}
        return int(lines[0].split()[1]), headers, body

    def listed(self):
        rows = [
            line.split("\t")
            for line in self.site.list.decode().splitlines()
            if not line.startswith("#")
        ]
        return {r[0]: r for r in rows}

    def test_the_site(self):
        status, headers, body = self.ask("/player/?movie=x&play")
        self.assertEqual((status, headers["content-type"]), (200, "text/html; charset=utf-8"))
        self.assertEqual(body.count(b"MM_MOVIES_URL"), 1)
        self.assertLess(body.index(b"MM_MOVIES_URL"), body.index(b"<script>1"))
        self.assertIn(b'MM_CONTENT = "original"', body)
        self.assertEqual(self.ask("/")[1]["location"], "/player/")
        self.assertEqual(self.ask("/player?a=b")[1]["location"], "/player/?a=b")
        _, headers, _ = self.ask("/player/app.js?v=123")
        self.assertEqual(headers["content-type"], "text/javascript; charset=utf-8")
        _, headers, body = self.ask("/player/app_bg.wasm")
        self.assertEqual((headers["content-type"], body), ("application/wasm", b"\0asm"))

    def test_the_list(self):
        status, _, body = self.ask("/data/movies/list.tsv")
        self.assertEqual((status, body), (200, self.site.list))
        listed = self.listed()
        self.assertEqual(listed["My Club/A/one.zip/First.3mm"][1:3], ["5", ""])
        self.assertEqual(listed["My Club/A/broken.VMM"][2], serve_local.WONT_OPEN)
        self.assertEqual(listed["My Club/later.3mm"][2], "")
        self.assertEqual(listed[f"My Club/A/{ODD}"][2], serve_local.NEEDS_ADD_ON)
        self.assertEqual(len(listed), 5 if self.bytes_name else 4)
        self.assertEqual(self.site.movies, len(listed))
        for row in listed.values():
            status, headers, body = self.ask("/data/movies/" + row[3])
            self.assertEqual((status, len(body)), (200, int(row[1])), row)
            self.assertEqual(headers["content-type"], "application/octet-stream")

    def test_nothing_else(self):
        for target in [
            "/data/movies/",
            "/data/",
            "/player/nothing.js",
            "/secret.txt",
            "/player/.hidden",
            "/player/link.js",
            "/data/movies/left-over.3mm",
            "/data/movies/My%20Club/",
            "/data/movies/My%20Club/A",
            "/data/movies/My%20Club/A/",
            "/data/movies/My%20Club/A/notes.txt",
            "/data/movies/My%20Club/A/.hidden.3mm",
            "/data/movies/My%20Club/.git/x.3mm",
            "/data/movies/My%20Club/link.3mm",
            "/data/movies/My%20Club/linked/outside.3mm",
            "/data/movies/My%20Club/../outside.3mm",
            "/data/movies/My%20Club/%2e%2e/outside.3mm",
            "/data/movies/My%20Club/%2E%2E%2Foutside.3mm",
            "/data/movies/My%20Club/..%5coutside.3mm",
            "/data/movies/My%20Club/A/../later.3mm",
            "/data/movies/My%20Club/A//one.zip/First.3mm",
            "/data/movies/My%20Club/later.3mm%00",
            "/data/movies/My%20Club/%252e%252e/outside.3mm",
            "/../store/outside.3mm",
            "/..%2fstore/outside.3mm",
            "//etc/passwd",
            "/etc/passwd",
            "/%2fetc/passwd",
            "http://127.0.0.1/player/",
            "player/",
            "*",
            f"/data/movies/{self.movies}/later.3mm",
            b"/\xff\xfe",
        ]:
            status, _, body = self.ask(target)
            self.assertIn(status, (400, 404), target)
            self.assertNotIn(b"secret", body, target)

    def test_read_only(self):
        movie = "/data/movies/My%20Club/A/one.zip/First.3mm"
        status, headers, body = self.ask(movie, "HEAD")
        self.assertEqual((status, headers["content-length"], body), (200, "5", b""))
        for method in ("POST", "PUT", "DELETE", "PATCH", "OPTIONS", "PROPFIND"):
            self.assertEqual(self.ask(movie, method)[0], 501, method)
        self.assertEqual(self.ask(movie)[2], b"first")

    def test_asking_again(self):
        movie = "/data/movies/My%20Club/A/one.zip/First.3mm"
        tag = self.ask(movie)[1]["etag"]
        status, _, body = self.ask(movie, more=f"If-None-Match: {tag}\r\n")
        self.assertEqual((status, body), (304, b""))

    def test_hosts(self):
        own = socket.gethostname().split(".")[0]
        for host in ("localhost:8080", "192.168.1.5:8080", "[::1]:80", own, own + ".lan:80"):
            self.assertEqual(self.ask("/player/", host=host)[0], 200, host)
        for host in ("movies.example.com", "", "127.0.0.1.example.com", "[", "localhost.example"):
            self.assertEqual(self.ask("/player/", host=host)[0], 403, host)

    def test_only_the_private_network(self):
        for address, ok in [("192.168.1.9", True), ("127.0.0.1", True), ("8.8.8.8", False)]:
            self.assertEqual(self.server.verify_request(None, (address, 1)), ok, address)

    @unittest.skipUnless(hasattr(os, "symlink") and hasattr(os, "mkfifo"), "links and pipes")
    def test_files_changed_since(self):
        url = "/data/movies/My%20Club/later.3mm"
        path = self.movies / "later.3mm"
        self.assertEqual(self.ask(url)[0], 200)
        path.unlink()
        self.assertEqual(self.ask(url)[0], 404)
        os.symlink(self.top / "store/outside.3mm", path)
        self.assertEqual(self.ask(url)[0], 404)
        path.unlink()
        os.mkfifo(path)
        self.assertEqual(self.ask(url)[0], 404)
        path.unlink()
        write(path, b"later")
        self.assertEqual(self.ask(url)[0], 200)

    def test_arguments(self):
        self.assertEqual(serve_local.movie_set(f"A b={self.top}"), ("A b", str(self.top)))
        for bad in ("x", f"={self.top}", f"a/b={self.top}", f"..={self.top}", "x=/no/such/folder"):
            with self.assertRaises(Exception):
                serve_local.movie_set(bad)
        with self.assertRaises(SystemExit):
            serve_local.Site(self.top / "store", [])


if __name__ == "__main__":
    unittest.main()
