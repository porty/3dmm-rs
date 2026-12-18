#!/usr/bin/env python3
"""Serve the movie player and your own folders of movies, on this computer or to your network.

    scripts/serve-local.py --movies Community=/data/movies            this computer only
    scripts/serve-local.py --movies Community=/data/movies --lan      the home network too

The player lists the movies (.3mm, .vmm) of each --movies NAME=DIR (repeatable) in a folder
NAME, with the folders they are in, beside the samples. Nothing is copied: they are served
from where they are, and the player fetches one only when it is chosen. The site is --site
(default target/site-local), built there first with scripts/web-site.sh if it isn't yet
(--build: again); see docs/web.md, "Your own movies on your network".

Only GET and HEAD, and only the files found when it starts: the site's own, and the listed
movies (no links, hidden files or other files, and no directory listings). There is no
password: whoever can reach the address can watch. --lan answers only addresses of private
networks. The server goes by its addresses and this computer's own names; --host NAME
(repeatable) adds another, such as one the router gives it.

On plain HTTP, browsers leave out some features for pages of other computers; the player
works without them, but downloads the 80 MB of content again in a new tab unless the
browser's HTTP cache has them. --cert and --key serve HTTPS.

If DIR or the folder it is in has an index.json of scripts/community (a list of records with
"key", the path, "decode" and "load", "missing_products"), the list marks the movies that did
not load there, and those that need an add-on's content.

Only the Python standard library is used.
"""

import argparse
import collections
import email.utils
import hashlib
import http.server
import io
import ipaddress
import json
import os
import pathlib
import re
import shutil
import socket
import ssl
import stat
import struct
import subprocess
import sys
import threading
import time
import urllib.parse

REPO = pathlib.Path(__file__).resolve().parent.parent
MOVIES = (".3mm", ".vmm")
# What a site built by scripts/web-site.sh has at its top: nothing else there is served.
SITE = {"index.html", "favicon.svg", "player", "editor", "actors", "backgrounds", "data"}
LIST = "data/movies/list.tsv"
WONT_OPEN = "won't open"
NEEDS_ADD_ON = "needs add-on"
# Connections at a time, in all and from one address: a browser keeps up to 6.
MOST, MOST_EACH = 128, 32
# Seconds an open connection may wait for its next request, a request may take to arrive
# once begun, and the client may take to accept the next 256 KB of an answer.
IDLE, ARRIVING, SENDING = 20, 10, 60
TYPES = {
    ".html": "text/html; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".wasm": "application/wasm",
    ".svg": "image/svg+xml",
    ".ttf": "font/ttf",
    ".txt": "text/plain; charset=utf-8",
    ".tsv": "text/tab-separated-values; charset=utf-8",
}


# Whether the system opens files from an open folder (not Windows).
STEPS = os.open in os.supports_dir_fd and hasattr(os, "O_NOFOLLOW") and hasattr(os, "O_DIRECTORY")


class File:
    """A file that may be served: `rel` under the folder `root`."""

    def __init__(self, root, rel):
        self.root = os.path.realpath(root)
        self.path = os.path.join(self.root, rel)

    def open(self):
        """The file, opened, and its `stat`; OSError if it is not (any more) a plain file
        inside its folder, reached without links."""
        # (Not waiting for a pipe.)
        flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NONBLOCK", 0)
        if STEPS:
            fd = self.walk(flags)
        else:
            if os.path.realpath(self.path) != self.path:
                raise PermissionError(self.path)
            fd = os.open(self.path, flags)
        f = os.fdopen(fd, "rb")
        st = os.fstat(fd)
        # Without `walk`: it is still what the path names, with no link on the way.
        same = STEPS or (
            os.path.realpath(self.path) == self.path
            and os.path.samestat(st, os.lstat(self.path))
        )
        if not (same and stat.S_ISREG(st.st_mode)):
            f.close()
            raise PermissionError(self.path)
        return f, st

    def walk(self, flags):
        """The file opened a folder at a time, each from the one before and none a link: no
        folder can be swapped for a link between a check and its use."""
        names = [n for n in self.path.split("/") if n]
        if ".." in names or "." in names:
            raise PermissionError(self.path)
        folder = os.O_DIRECTORY | os.O_NOFOLLOW | getattr(os, "O_PATH", os.O_RDONLY)
        fd = os.open("/", folder)
        try:
            for name in names[:-1]:
                fd, above = os.open(name, folder, dir_fd=fd), fd
                os.close(above)
            return os.open(names[-1], flags | os.O_NOFOLLOW, dir_fd=fd)
        finally:
            os.close(fd)


def files_in(root):
    """The plain files under `root`, as paths relative to it with `/`; links and hidden
    files and folders are left out."""
    root = os.path.realpath(root)
    for folder, folders, names in os.walk(root):
        folders[:] = sorted(
            f
            for f in folders
            if not f.startswith(".") and not os.path.islink(os.path.join(folder, f))
        )
        for name in sorted(names):
            path = os.path.join(folder, name)
            if not name.startswith(".") and stat.S_ISREG(os.lstat(path).st_mode):
                yield os.path.relpath(path, root).replace(os.sep, "/")


def known_notes(root, movies):
    """What an index.json in `root`, or beside it, says of `movies` (paths in `root`), by
    path: that one did not load, or needs an add-on's content."""
    root = pathlib.Path(root).resolve()
    for index, inner in ((root / "index.json", ""), (root.parent / "index.json", root.name + "/")):
        try:
            notes = {}
            for r in json.loads(index.read_text(encoding="utf-8")):
                if any(r.get(k) not in (None, "ok") for k in ("decode", "load")):
                    notes[r["key"]] = WONT_OPEN
                elif r.get("missing_products"):
                    notes[r["key"]] = NEEDS_ADD_ON
                else:
                    notes[r["key"]] = ""
        except (OSError, ValueError, TypeError, KeyError, AttributeError):
            continue
        # One beside `root` has paths from there, or (scripts/community) from `root`:
        # whichever fits more of the movies, for all of them.
        start = max("", inner, key=lambda start: sum(start + m in notes for m in movies))
        return {m: notes.get(start + m, "") for m in movies}
    return {}


def quote(path):
    """`path` for a URL: the bytes the disk has, whatever they are."""
    return urllib.parse.quote(os.fsencode(path), safe="/~")


def shown(path):
    """`path` as text for the list: no bytes that aren't UTF-8, no tabs or line breaks."""
    text = os.fsencode(path).decode("utf-8", "replace")
    return "".join(c if c.isprintable() else "\N{REPLACEMENT CHARACTER}" for c in text)


def told_apart(paths):
    """`shown` of each of `paths`, no two alike: "a (2).3mm" for a second "a.3mm"."""
    out = {p: p for p in paths if shown(p) == p}
    taken = set(out)
    for path in paths:
        if path in out:
            continue
        stem, ext = os.path.splitext(shown(path))
        n, text = 1, stem + ext
        while text in taken:
            n += 1
            text = f"{stem} ({n}){ext}"
        taken.add(text)
        out[path] = text
    return out


def movie_sets(sets):
    """The URL paths (bytes) and files of the movies of `sets` (`(name, folder)` pairs), and
    the list of them for the player (`mm_web::parse_movie_list`)."""
    served, lines = {}, ["# path<TAB>size<TAB>note<TAB>url; made by scripts/serve-local.py"]
    for name, root in sets:
        movies = [rel for rel in files_in(root) if rel.lower().endswith(MOVIES)]
        notes = known_notes(root, movies)
        texts = told_apart([f"{name}/{rel}" for rel in movies])
        for rel in movies:
            path = f"{name}/{rel}"
            file = File(root, rel)
            served[b"/data/movies/" + os.fsencode(path)] = file
            size = os.lstat(file.path).st_size
            lines.append(f"{texts[path]}\t{size}\t{notes.get(rel, '')}\t{quote(path)}")
    return served, ("\n".join(lines) + "\n").encode()


def site_files(root):
    """The URL paths (bytes) and files of a built site."""
    return {
        b"/" + os.fsencode(rel): File(root, rel)
        for rel in files_in(root)
        if rel.split("/")[0] in SITE and not rel.startswith("data/movies/")
    }


class Site:
    """Everything served: files by URL path, and what is made here."""

    def __init__(self, root, sets):
        self.files = site_files(root)
        for needed in (b"/player/index.html", b"/player/app.js", b"/player/app_bg.wasm"):
            if needed not in self.files:
                raise SystemExit(f"{root}: not a site of scripts/web-site.sh (no {needed.decode()})")
        movies, self.list = movie_sets(sets)
        self.movies = len(movies)
        self.files.update(movies)
        # What the player's page is told: where the list is, and to load the content.
        told = [f'globalThis.MM_MOVIES_URL = "../{LIST}";']
        if b"/data/content/files.tsv" in self.files:
            told.append('globalThis.MM_CONTENT = "original";')
        self.told = f"<script>{' '.join(told)}</script>\n".encode()
        self.only_player = b"/editor/index.html" not in self.files

    def find(self, target):
        """What request target `target` is: a `File`, `(type, bytes)`, a redirect (str), or
        None."""
        if not target.startswith("/"):
            return None
        path = urllib.parse.unquote_to_bytes(target.split("?")[0].split("#")[0])
        if path == b"/" and self.only_player:
            return "/player/"
        if path in (b"/player", b"/editor", b"/actors", b"/backgrounds"):
            return path.decode() + "/"
        if path.endswith(b"/"):
            path += b"index.html"
        if path == b"/" + LIST.encode():
            return (TYPES[".tsv"], self.list)
        file = self.files.get(path)
        if file and path == b"/player/index.html":
            f, _ = file.open()
            with f:
                page = f.read()
            return (TYPES[".html"], page.replace(b"<script", self.told + b"<script", 1))
        return file


def own_names():
    """This computer's names: localhost, its own, and that in `.local`."""
    name = socket.gethostname().lower()
    own = name.split(".")[0]
    return {"localhost", name, own, own + ".local"}


def full_name():
    """Its full name, if the system knows one (asking can take a while)."""
    full = socket.getfqdn().lower()
    return {full} if full.split(".")[0] == socket.gethostname().lower().split(".")[0] else set()


def host_ok(host, names):
    """Whether a Host header is this server's: an address, or exactly one of `names`. (A web
    page elsewhere can point a name of its own at an address in the home network and read the
    answers: that name is refused.)"""
    m = re.fullmatch(r"(?:\[([0-9a-f:.]+)\]|([a-z0-9._-]+))(?::[0-9]{1,5})?", (host or "").lower())
    if not m:
        return False
    name = m[1] or m[2].removesuffix(".")
    try:
        ipaddress.ip_address(name)
        return True
    except ValueError:
        return name in names


class Arriving(io.RawIOBase):
    """What a connection receives, in time or not at all: a timeout on the socket alone
    starts again with every byte."""

    def __init__(self, connection):
        self.connection = connection
        self.wait()

    def wait(self):
        """For the next request."""
        self.by, self.begun = time.monotonic() + IDLE, False

    def readable(self):
        return True

    def readinto(self, buffer):
        left = self.by - time.monotonic()
        if left <= 0:
            raise TimeoutError("too slow")
        self.connection.settimeout(left)
        n = self.connection.recv_into(buffer)
        if not self.begun:
            self.by, self.begun = time.monotonic() + ARRIVING, True
        return n


OTHER_NAME = (
    "This server does not know itself by that name. Open it by its address, or start it "
    "with --host and the name"
)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "3dmm-rs"
    sys_version = ""

    def setup(self):
        super().setup()
        self.rfile.close()
        self.arriving = Arriving(self.connection)
        self.rfile = io.BufferedReader(self.arriving)

    def handle_one_request(self):
        self.arriving.wait()
        super().handle_one_request()

    def do_GET(self):
        self.answer(True)

    def do_HEAD(self):
        self.answer(False)

    def answer(self, body):
        self.connection.settimeout(SENDING)
        if not host_ok(self.headers.get("Host"), self.server.names):
            return self.refuse(403, OTHER_NAME)
        if self.headers.get("Content-Length") or self.headers.get("Transfer-Encoding"):
            self.close_connection = True  # (its body isn't read)
        try:
            found = self.server.site.find(self.path)
            if found is None:
                return self.refuse(404)
            if isinstance(found, str):
                self.send_response(302)
                query = self.path.partition("?")[2]
                self.send_header("Location", found + ("?" + query if query else ""))
                self.send_header("Content-Length", "0")
                return self.end_headers()
            if isinstance(found, tuple):
                kind, data = found
                tag = hashlib.sha256(data).hexdigest()[:32]
                if self.head(kind, len(data), tag) and body:
                    self.wfile.write(data)
                return None
            f, st = found.open()
        except OSError:
            return self.refuse(404)
        with f:
            kind = TYPES.get(os.path.splitext(found.path)[1].lower(), "application/octet-stream")
            tag = f"{st.st_size:x}-{st.st_mtime_ns:x}"
            if self.head(kind, st.st_size, tag, st.st_mtime) and body:
                shutil.copyfileobj(f, self.wfile, 1 << 18)
        return None

    def head(self, kind, size, tag, modified=None):
        """Send the headers; whether the body is to follow (not if the browser has it)."""
        tag = f'"{tag}"'
        known = tag in (self.headers.get("If-None-Match") or "")
        self.send_response(304 if known else 200)
        if not known:
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(size))
        self.send_header("ETag", tag)
        if modified is not None:
            self.send_header("Last-Modified", email.utils.formatdate(modified, usegmt=True))
        # Kept by the browser, asked about each time.
        self.send_header("Cache-Control", "no-cache")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Referrer-Policy", "no-referrer")
        self.end_headers()
        return not known

    def refuse(self, code, why=None):
        self.send_error(code, explain=why)

    def log_message(self, format, *args):  # noqa: A002 (the name it has there)
        if self.server.verbose:
            super().log_message(format, *args)


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    verbose = False

    def __init__(self, address, site, private_only=False, tls=None, names=()):
        if ":" in address[0]:
            self.address_family = socket.AF_INET6
        self.site = site
        self.private_only = private_only
        self.names = own_names() | {*names}
        threading.Thread(target=lambda: self.names.update(full_name()), daemon=True).start()
        self.open = collections.Counter()  # connections, by address
        self.opening = threading.Lock()
        super().__init__(address, Handler)
        if tls:
            # The handshake is done by the connection's own thread, as it first reads.
            self.socket = tls.wrap_socket(
                self.socket, server_side=True, do_handshake_on_connect=False
            )

    def server_bind(self):
        # (HTTPServer's own looks this computer's name up, which can take a while.)
        http.server.socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    def verify_request(self, request, client_address):
        return not self.private_only or not ipaddress.ip_address(client_address[0]).is_global

    def process_request(self, request, client_address):
        # Too many at once: no thread for it.
        who = client_address[0]
        with self.opening:
            full = sum(self.open.values()) >= MOST or self.open[who] >= MOST_EACH
            if not full:
                self.open[who] += 1
        if full:
            return self.shutdown_request(request)
        try:
            return super().process_request(request, client_address)
        except BaseException:
            self.closed(who)  # (no thread)
            raise

    def process_request_thread(self, request, client_address):
        try:
            super().process_request_thread(request, client_address)
        finally:
            self.closed(client_address[0])

    def closed(self, who):
        with self.opening:
            self.open[who] -= 1
            if not self.open[who]:
                del self.open[who]

    def handle_error(self, request, client_address):
        # A browser that went away, a handshake that failed: nothing to say.
        if self.verbose or not isinstance(sys.exc_info()[1], OSError):
            super().handle_error(request, client_address)


def own_addresses():
    """This computer's IPv4 addresses, the one of its usual network first."""
    out = []
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))  # only chooses a route: nothing is sent
            out.append(s.getsockname()[0])
        except OSError:
            pass
        try:
            import fcntl

            for _, name in socket.if_nameindex():
                try:
                    r = fcntl.ioctl(s, 0x8915, struct.pack("256s", name.encode()[:15]))  # SIOCGIFADDR
                    out.append(socket.inet_ntoa(r[20:24]))
                except OSError:
                    continue
        except (ImportError, AttributeError):
            pass
    return [a for a in dict.fromkeys(out) if not a.startswith("127.")]


def movie_set(arg):
    name, eq, folder = arg.partition("=")
    if not eq or not name.strip() or "/" in name or name in (".", "..") or not name.isprintable():
        raise argparse.ArgumentTypeError(f"NAME=DIR, not {arg!r}")
    if name.lstrip().startswith("#"):
        raise argparse.ArgumentTypeError(f"a NAME can't start with # (a comment in the list): {arg!r}")
    if not os.path.isdir(folder):
        raise argparse.ArgumentTypeError(f"{folder}: no such folder")
    return name, folder


def host_name(arg):
    name = arg.strip().lower().removesuffix(".")
    if not re.fullmatch(r"[a-z0-9_-]+(\.[a-z0-9_-]+)*", name):
        raise argparse.ArgumentTypeError(f"a name such as box.lan, not {arg!r}")
    return name


def first_dir(*candidates):
    return next((c for c in candidates if c and os.path.isdir(c)), None)


def build(args):
    content = args.content or first_dir(
        os.environ.get("MM_CONTENT_DIR"), REPO.parent / "3DMM-McZees-Cut/content-files"
    )
    samples = args.samples or first_dir(
        os.environ.get("MM_SAMPLES_DIR"), REPO.parent / "Microsoft-3D-Movie-Maker/cd3/SAMPLES"
    )
    font = args.soundfont or REPO / "target/soundfont/GeneralUser-GS.sf2"
    if not content or not samples:
        raise SystemExit(
            "To build the site, say where the content files and the sample movies are: "
            "--content DIR --samples DIR (docs/web.md)"
        )
    cmd = [str(REPO / "scripts/web-site.sh"), str(args.site), "--apps", "movie-player"]
    cmd += ["--content", str(content), "--samples", str(samples)]
    if os.path.isfile(font):
        cmd += ["--soundfont", str(font)]
    else:
        print(f"No SoundFont ({font}): MIDI music won't play (scripts/get-soundfont.sh)")
    print("Building the site:", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True)


def main():
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    p.add_argument("--movies", metavar="NAME=DIR", type=movie_set, action="append", default=[])
    p.add_argument("--site", type=pathlib.Path, default=REPO / "target/site-local")
    p.add_argument("--build", action="store_true", help="build the site again")
    p.add_argument("--content", type=pathlib.Path, help="to build: the content files")
    p.add_argument("--samples", type=pathlib.Path, help="to build: the sample movies")
    p.add_argument("--soundfont", type=pathlib.Path, help="to build: a .sf2")
    where = p.add_mutually_exclusive_group()
    where.add_argument("--lan", action="store_true", help="serve to the home network")
    where.add_argument("--bind", default="127.0.0.1", metavar="ADDRESS")
    p.add_argument(
        "--host", metavar="NAME", type=host_name, action="append", default=[],
        help="another name this computer goes by on the network",
    )
    p.add_argument("--port", type=int, default=8080)
    p.add_argument("--cert", help="HTTPS: the certificate (PEM)")
    p.add_argument("--key", help="HTTPS: its key (PEM)")
    p.add_argument("--verbose", action="store_true", help="log every request")
    args = p.parse_args()
    if bool(args.cert) != bool(args.key):
        p.error("--cert and --key go together")
    names = [n.lower() for n, _ in args.movies]
    if len(set(names)) != len(names):
        p.error("each --movies needs its own NAME")
    tls = None
    if args.cert:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(args.cert, args.key)

    if args.build or not (args.site / "player/index.html").is_file():
        build(args)
    site = Site(args.site, args.movies)
    bind = "0.0.0.0" if args.lan else args.bind
    try:
        server = Server((bind, args.port), site, private_only=args.lan, tls=tls, names=args.host)
    except OSError as e:
        raise SystemExit(f"{bind} port {args.port}: {e.strerror or e}") from e
    server.verbose = args.verbose

    scheme, port = ("https" if tls else "http"), server.server_port
    every = ipaddress.ip_address(bind).is_unspecified if bind[0].isdigit() or ":" in bind else False
    hosts = [*own_addresses(), "localhost"] if every else [bind]
    print(f"{site.movies} movies besides the samples. Open in a browser:")
    for h in hosts:
        print(f"  {scheme}://{f'[{h}]' if ':' in h else h}:{port}/player/")
    if every:
        print("From another computer, use the first that works. (A firewall on this computer")
        print(f"must let TCP port {port} in.) Anyone on the network can watch.")
    print("Ctrl+C stops it.", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print()
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
