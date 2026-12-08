#!/usr/bin/env python3
"""Fetch the community movie corpus from the Internet Archive into a local store.

See docs/community-corpus.md. The movies are other people's work with unclear rights: they
are for local testing only and nothing fetched or derived from them goes into the
repository. Only the Python standard library is used.

  community.py list [--items B,C]          the zips each item holds, with sizes (one
                                           metadata request per item)
  community.py fetch [--items B,C] [--count N] [--max-bytes SIZE]
                                           download (resumably, one at a time, at least
                                           --delay seconds apart), check each zip's MD5
                                           and SHA-1 against the archive's, and extract it
  community.py extract [--again]           extract the zips already downloaded (--again:
                                           every one again, replacing what was taken)
  community.py status                      what is in the store

The store is --store DIR, else $MM_COMMUNITY_DIR, else target/community in the
repository. Its layout:

  meta/<item>.json            the item's metadata, as the archive gave it
  zips/<item>/<path>          the downloaded zips (`<path>.part` while downloading)
  x/<item>/<path>/            each zip's movies (.3mm, and .vmm and .nmm), .wav and .mid
                              files, names flattened; also those of zips inside it
  x/<item>/<path>.skipped     what extraction refused or left out, one line each
  fetch.log                   what each run did
"""

import argparse
import hashlib
import http.client
import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.error
import urllib.request
import zipfile
import zlib

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parent.parent
USER_AGENT = "3dmm-rs-research/0.1"
# The gallery's letters; I and J were uploaded again as 3dmmI1 and 3dmmJ1.
ITEMS = ["3dmm" + c + ("1" if c in "IJ" else "") for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ"]
ARCHIVE = "https://archive.org"

# What extraction takes out of a zip; anything else is listed in the .skipped file.
# .vmm: a movie saved by v3DMM (the mod loader); .nmm: by Nickelodeon 3D Movie Maker.
MOVIES = {".3mm", ".vmm", ".nmm"}
KEEP = MOVIES | {".wav", ".mid", ".midi", ".rmi"}
# Limits per zip. The gallery's zips hold one movie (a few with sounds); its largest is
# about 16 MB compressed.
MAX_ENTRIES = 256
MAX_FILE = 256 << 20
MAX_TOTAL = 512 << 20
MAX_RATIO = 200  # uncompressed / compressed, for an entry over 1 MB
MAX_INNER = 64 << 20  # a zip inside a zip, read into memory
MAX_NAME = 128  # longer extracted names are shortened
UNZIP_SECONDS = 120  # wall-clock limit for one `unzip -p`


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Redirects come back as HTTPErrors, so Fetcher.open follows each hop itself, after
    the delay, and only to the archive over HTTPS."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def store_dir(arg):
    if arg:
        return pathlib.Path(arg).resolve()
    env = os.environ.get("MM_COMMUNITY_DIR")
    if env:
        return pathlib.Path(env).resolve()
    return REPO / "target" / "community"


def prepare_store(store):
    """Make the store, and keep it out of git: inside a git checkout (any parent with a
    `.git`), write a `.gitignore` of `*` into it before anything else, unless it has one.
    Nothing fetched or derived may be committed."""
    store.mkdir(parents=True, exist_ok=True)
    ignore = store / ".gitignore"
    if ignore.exists():
        return
    for d in [store, *store.parents]:
        if (d / ".git").exists():
            ignore.write_text("# The community movie corpus: never commit any of it.\n*\n")
            return


def safe_rel(name):
    """A path from the archive's metadata as a relative path inside the store, or None
    when it isn't one we accept (absolute, `..`, odd characters)."""
    if not isinstance(name, str) or not name or len(name) > 255 or "\\" in name:
        return None
    parts = name.split("/")
    for p in parts:
        if p in ("", ".", "..") or not re.fullmatch(r"[A-Za-z0-9 ._()&'+,!#-]+", p):
            return None
        if p.startswith(".") or p.startswith("-"):
            return None
    return pathlib.PurePosixPath(*parts)


def safe_member_name(name):
    """A zip entry's base name, made safe to create in a fresh directory, or None."""
    base = name.replace("\\", "/").rsplit("/", 1)[-1]
    base = re.sub(r"[^A-Za-z0-9 ._()&'+,!#-]", "_", base).strip(" .")
    if len(base) > MAX_NAME:
        stem, ext = os.path.splitext(base)
        if len(ext) > 16:
            return None
        base = stem[: MAX_NAME - len(ext)].rstrip(" .") + ext
    if not base or base in (".", "..") or base.startswith("."):
        return None
    if base.startswith("-"):
        base = "_" + base[1:]
    return base


class Fetcher:
    def __init__(self, store, delay, log=print):
        self.store = store
        self.delay = delay
        self.last = 0.0
        self.log = log

    def wait(self):
        now = time.monotonic()
        if now - self.last < self.delay:
            time.sleep(self.delay - (now - self.last))
        self.last = time.monotonic()

    def finished(self):
        """A response's body has been read: the delay counts from now."""
        self.last = time.monotonic()

    def open(self, url, headers=None, tries=6, hops=5):
        """urlopen with the rate limit, our User-Agent, backoff on 429 and 5xx, and
        redirects followed one request at a time (each after the delay). The caller reads
        the body and then calls finished()."""
        backoff = 10.0
        attempt = 0
        while True:
            self.wait()
            req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(headers or {})})
            try:
                return OPENER.open(req, timeout=60)
            except urllib.error.HTTPError as e:
                self.finished()
                if e.code in (301, 302, 303, 307, 308):
                    e.close()
                    to = urllib.parse.urljoin(url, e.headers.get("Location", ""))
                    host = urllib.parse.urlsplit(to).hostname or ""
                    if hops <= 0 or urllib.parse.urlsplit(to).scheme != "https" or not (
                        host == "archive.org" or host.endswith(".archive.org")
                    ):
                        raise RuntimeError(f"refusing a redirect to {to!r}") from e
                    hops -= 1
                    url = to
                    continue
                attempt += 1
                if e.code == 416:
                    raise
                if e.code != 429 and e.code < 500 or attempt >= tries:
                    raise
                retry = e.headers.get("Retry-After")
                pause = float(retry) if retry and retry.isdigit() else backoff
                self.log(f"  {e.code} from the archive; waiting {pause:.0f} s")
                time.sleep(pause)
                backoff = min(backoff * 2, 600)
            except (urllib.error.URLError, TimeoutError, ConnectionError,
                    http.client.HTTPException) as e:
                self.finished()
                attempt += 1
                if attempt >= tries:
                    raise
                self.log(f"  {e}; waiting {backoff:.0f} s")
                time.sleep(backoff)
                backoff = min(backoff * 2, 600)

    def metadata(self, item, refresh=False):
        path = self.store / "meta" / f"{item}.json"
        if path.exists() and not refresh:
            return json.loads(path.read_text())
        try:
            with self.open(f"{ARCHIVE}/metadata/{item}") as r:
                data = json.loads(r.read(64 << 20))
        except http.client.HTTPException as e:
            raise RuntimeError(f"{item}: metadata: {e!r}") from e
        finally:
            self.finished()
        if not data.get("files"):
            raise RuntimeError(f"{item}: no files in the archive's metadata")
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps(data, indent=1))
        tmp.replace(path)
        return data

    def zips(self, item, meta):
        """(relative path, size, md5, sha1) of each zip the item holds."""
        out = []
        for f in meta.get("files", []):
            if f.get("format") != "ZIP" and not str(f.get("name", "")).lower().endswith(".zip"):
                continue
            rel = safe_rel(f.get("name"))
            if rel is None:
                self.log(f"  {item}: refusing the name {f.get('name')!r}")
                continue
            try:
                size = int(f["size"])
            except (KeyError, ValueError):
                self.log(f"  {item}/{rel}: no size in the metadata; skipped")
                continue
            if not re.fullmatch(r"[0-9a-f]{32}", f.get("md5", "")):
                self.log(f"  {item}/{rel}: no MD5 in the metadata; skipped")
                continue
            out.append((rel, size, f["md5"], f.get("sha1")))
        return sorted(out, key=lambda z: str(z[0]).lower())

    def download(self, item, rel, size, md5, sha1):
        """Download one zip unless it is already here and checks out. True if it is here
        and good afterwards."""
        dest = self.store / "zips" / item / rel
        if dest.exists():
            if dest.stat().st_size == size and check_sums(dest, md5, sha1):
                return True
            self.log(f"  {item}/{rel}: bad copy, downloading again")
            dest.unlink()
        part = dest.with_name(dest.name + ".part")
        part.parent.mkdir(parents=True, exist_ok=True)
        have = part.stat().st_size if part.exists() else 0
        if have > size:
            part.unlink()
            have = 0
        url = f"{ARCHIVE}/download/{item}/" + "/".join(urllib.request.quote(p) for p in rel.parts)
        if have < size:
            headers = {"Range": f"bytes={have}-"} if have else {}
            try:
                with self.open(url, headers) as r:
                    if have and r.status != 206:
                        have = 0  # the server sent it whole
                    with open(part, "r+b" if have else "wb") as f:
                        f.seek(have)
                        f.truncate()
                        while True:
                            chunk = r.read(1 << 16)
                            if not chunk:
                                break
                            if f.tell() + len(chunk) > size:
                                f.write(chunk)
                                raise RuntimeError("larger than the metadata says")
                            f.write(chunk)
            except urllib.error.HTTPError as e:
                if e.code == 416:
                    part.unlink(missing_ok=True)
                self.log(f"  {item}/{rel}: {e}")
                return False
            except RuntimeError as e:
                # Larger than the metadata says, or a refused redirect.
                if part.exists() and part.stat().st_size > size:
                    part.unlink()
                self.log(f"  {item}/{rel}: {e}")
                return False
            except (OSError, http.client.HTTPException) as e:
                # Cut off (IncompleteRead, a reset): keep the part to resume.
                self.log(f"  {item}/{rel}: {e!r}; will resume")
                return False
            finally:
                self.finished()
        got = part.stat().st_size
        if got < size:
            self.log(f"  {item}/{rel}: {got} of {size} bytes; will resume")
            return False
        if got != size or not check_sums(part, md5, sha1):
            self.log(f"  {item}/{rel}: checksum mismatch; removed, will be fetched again")
            part.unlink()
            return False
        part.replace(dest)
        return True


def check_sums(path, md5, sha1):
    m, s = hashlib.md5(), hashlib.sha1()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            m.update(chunk)
            s.update(chunk)
    return m.hexdigest() == md5 and (not sha1 or s.hexdigest() == sha1)


# What reading a damaged zip can raise.
ZIP_ERRORS = (zipfile.BadZipFile, zlib.error, ValueError, NotImplementedError, EOFError,
              OSError, RuntimeError)


def eocd_entries(tail):
    """The entry count the end-of-central-directory record in TAIL (a zip's last 64 KiB
    and 22 bytes, or all of it) declares; checked before zipfile reads the directory.
    A Zip64 count (0xFFFF) is refused like any count over the limit."""
    i = tail.rfind(b"PK\x05\x06")
    if i < 0 or len(tail) < i + 22:
        raise zipfile.BadZipFile("no end-of-central-directory record")
    n = int.from_bytes(tail[i + 10:i + 12], "little")
    if n > MAX_ENTRIES:
        raise ValueError(f"{n} entries declared (limit {MAX_ENTRIES})")
    return n


def zip_tail(path):
    with open(path, "rb") as f:
        f.seek(0, os.SEEK_END)
        f.seek(max(0, f.tell() - (65535 + 22)))
        return f.read()


def unzip_member(zip_path, info, out_file, budget):
    """A member Python's zipfile can't decompress (PKZip 1's Shrink, Reduce, Implode),
    through Info-ZIP's `unzip -p`, with the same limits, checked against the entry's
    CRC-32. unzip takes the name as a pattern, so a name with wildcard characters (or
    one that would read as an option) is refused."""
    if re.search(r"[*?\[\]\\]", info.filename) or info.filename.startswith("-"):
        raise NotImplementedError("compression method not supported, and a name unzip can't take")
    if not shutil.which("unzip"):
        raise NotImplementedError("compression method not supported (and no unzip)")
    pattern = info.filename
    # UNZIP and UNZIPOPT would add options of the caller's choosing.
    env = {k: v for k, v in os.environ.items() if k not in ("UNZIP", "UNZIPOPT")}
    proc = subprocess.Popen(
        ["unzip", "-p", "-qq", str(zip_path), pattern],
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, env=env,
    )
    late = threading.Event()

    def stop():
        late.set()
        proc.kill()

    timer = threading.Timer(UNZIP_SECONDS, stop)
    timer.start()
    crc = written = 0
    try:
        while chunk := proc.stdout.read(1 << 16):
            written += len(chunk)
            budget(len(chunk))
            if written > info.file_size:
                raise ValueError("more data than declared")
            crc = zlib.crc32(chunk, crc)
            out_file.write(chunk)
    finally:
        timer.cancel()
        proc.stdout.close()
        if proc.poll() is None:
            proc.kill()
        proc.wait()
    if late.is_set():
        raise ValueError(f"unzip took over {UNZIP_SECONDS} s")
    if written != info.file_size or crc != info.CRC:
        raise ValueError("unzip gave data that does not match the entry")


def extract(zip_path, dest):
    """Extract a zip's movie files into DEST, which must not exist yet: made in a fresh
    temporary directory beside it and renamed into place when complete. Returns
    (kept names, skipped lines). Entry names are flattened to safe base names; only KEEP
    extensions are taken, and the movie files of zips inside the zip (one level); the
    limits above are enforced on the bytes actually read, not on what the zip declares."""
    if dest.exists():
        raise FileExistsError(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    kept, skipped = [], []
    total = [0]

    def budget(n):
        total[0] += n
        if total[0] > MAX_TOTAL:
            raise ValueError(f"over {MAX_TOTAL} bytes in all")

    def checked(info, label):
        if info.flag_bits & 0x1:
            skipped.append(f"encrypted: {label}")
            return False
        if info.file_size > MAX_FILE:
            skipped.append(f"too large: {label} ({info.file_size} bytes)")
            return False
        if info.file_size > 1 << 20 and info.file_size > MAX_RATIO * max(info.compress_size, 1):
            skipped.append(f"compression ratio too high: {label}")
            return False
        return True

    def free_name(name):
        stem, n = name, 1
        while (tmp / name).exists() or name.lower() in (k.lower() for k in kept):
            n += 1
            base, e = os.path.splitext(stem)
            name = f"{base}~{n}{e}"
        return name

    def walk(z, source, prefix, depth):
        infos = z.infolist()
        if len(infos) > MAX_ENTRIES:
            raise ValueError(f"{len(infos)} entries (limit {MAX_ENTRIES})")
        for info in infos:
            if info.is_dir():
                continue
            label = repr(prefix + info.filename)
            name = safe_member_name(info.filename)
            ext = os.path.splitext(name or "")[1].lower()
            if name is not None and ext == ".zip" and depth == 0:
                if not checked(info, label):
                    continue
                if info.file_size > MAX_INNER:
                    skipped.append(f"too large for a zip in a zip: {label} ({info.file_size} bytes)")
                    continue
                try:
                    with z.open(info) as src:
                        data = src.read(MAX_INNER + 1)
                    if len(data) > info.file_size:
                        raise ValueError("more data than declared")
                    budget(len(data))
                    eocd_entries(data[-(65535 + 22):])
                    with zipfile.ZipFile(io.BytesIO(data)) as inner:
                        walk(inner, None, prefix + info.filename + "/", depth + 1)
                except ZIP_ERRORS as e:
                    skipped.append(f"failed: {label}: {e}")
                    if total[0] > MAX_TOTAL:
                        raise
                continue
            if name is None or ext not in KEEP:
                skipped.append(f"not taken: {label} ({info.file_size} bytes)")
                continue
            if not checked(info, label):
                continue
            if depth:
                inner = os.path.splitext(prefix.rstrip("/"))[0] + "~" + name
                name = safe_member_name(inner) or name
            name = free_name(name)
            out = tmp / name
            written = 0
            try:
                with open(out, "xb") as f:
                    try:
                        src = z.open(info)
                    except NotImplementedError:
                        if source is None:
                            raise
                        unzip_member(source, info, f, budget)
                    else:
                        with src:
                            while chunk := src.read(1 << 16):
                                written += len(chunk)
                                budget(len(chunk))
                                if written > MAX_FILE or written > info.file_size:
                                    raise ValueError("more data than declared")
                                f.write(chunk)
            except ZIP_ERRORS as e:
                out.unlink(missing_ok=True)
                skipped.append(f"failed: {label}: {e}")
                if total[0] > MAX_TOTAL:
                    raise
                continue
            kept.append(name)

    tmp = pathlib.Path(tempfile.mkdtemp(prefix=".extract-", dir=dest.parent))
    try:
        eocd_entries(zip_tail(zip_path))
        with zipfile.ZipFile(zip_path) as z:
            walk(z, zip_path, "", 0)
        tmp.replace(dest)
    except BaseException:
        shutil.rmtree(tmp, ignore_errors=True)
        raise
    return kept, skipped


def extract_one(store, item, rel, log, again=False):
    zip_path = store / "zips" / item / rel
    dest = store / "x" / item / rel
    note = dest.with_name(dest.name + ".skipped")
    if again:
        shutil.rmtree(dest, ignore_errors=True)
        note.unlink(missing_ok=True)
    if dest.exists():
        return
    try:
        kept, skipped = extract(zip_path, dest)
    except Exception as e:  # noqa: BLE001 - one bad zip must not stop the run
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.mkdir(exist_ok=True)  # empty: tried, nothing taken
        skipped = [f"unreadable zip: {type(e).__name__}: {e}"]
        kept = []
    if skipped:
        note.write_text("".join(s + "\n" for s in skipped))
    if not any(os.path.splitext(k)[1].lower() in MOVIES for k in kept):
        log(f"  {item}/{rel}: no movie taken ({'; '.join(skipped) or 'empty'})")


def parse_size(s):
    m = re.fullmatch(r"(\d+(?:\.\d+)?)\s*([kKmMgG]?)[bB]?", s.strip())
    if not m:
        raise argparse.ArgumentTypeError(f"not a size: {s}")
    return int(float(m.group(1)) * {"": 1, "k": 1 << 10, "m": 1 << 20, "g": 1 << 30}[m.group(2).lower()])


def parse_items(s):
    if not s:
        return ITEMS
    out = []
    for part in s.split(","):
        p = part.strip()
        if not p:
            continue
        cand = [i for i in ITEMS if i.lower() in (p.lower(), "3dmm" + p.lower(), "3dmm" + p.lower() + "1")]
        if not cand:
            raise argparse.ArgumentTypeError(f"no item {p!r} (letters A-Z or 3dmmA...)")
        out.extend(c for c in cand if c not in out)
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--store", help="the store (default $MM_COMMUNITY_DIR or target/community)")
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("list", "fetch"):
        p = sub.add_parser(name)
        p.add_argument("--items", type=parse_items, default=ITEMS, help="letters or item ids, comma-separated")
        p.add_argument("--delay", type=float, default=2.0, help="seconds between requests (at least 2)")
        p.add_argument("--refresh", action="store_true", help="fetch the metadata again")
        if name == "fetch":
            p.add_argument("--count", type=int, help="at most this many zips (in all)")
            p.add_argument("--max-bytes", type=parse_size, help="at most this many bytes of zips (e.g. 200M)")
    p = sub.add_parser("extract")
    p.add_argument("--again", action="store_true", help="extract every zip again")
    sub.add_parser("status")
    a = ap.parse_args(argv)
    store = store_dir(a.store)
    prepare_store(store)

    logf = open(store / "fetch.log", "a")

    def log(msg):
        print(msg, flush=True)
        logf.write(time.strftime("%Y-%m-%d %H:%M:%S ") + msg + "\n")
        logf.flush()

    if a.cmd in ("list", "fetch"):
        if not (a.delay >= 2.0):  # also refuses NaN
            ap.error("--delay must be at least 2 seconds")
        f = Fetcher(store, a.delay, log)
        planned = []
        for item in a.items:
            try:
                meta = f.metadata(item, a.refresh)
            except (OSError, RuntimeError, ValueError) as e:
                log(f"{item}: metadata: {e}")
                continue
            planned.extend((item, *z) for z in f.zips(item, meta))
        if a.cmd == "list":
            for item, rel, size, _, _ in planned:
                print(f"{item}\t{rel}\t{size}")
            print(f"{len(planned)} zips, {sum(p[2] for p in planned)} bytes", file=sys.stderr)
            return 0
        if a.count is not None:
            planned = planned[: a.count]
        if a.max_bytes is not None:
            keep, total = [], 0
            for p in planned:
                if total + p[2] > a.max_bytes:
                    break
                keep.append(p)
                total += p[2]
            planned = keep
        total = sum(p[2] for p in planned)
        log(f"fetch: {len(planned)} zips, {total} bytes, into {store}")
        ok = failed = 0
        done_bytes = 0
        for i, (item, rel, size, md5, sha1) in enumerate(planned, 1):
            here = (store / "zips" / item / rel).exists()
            if f.download(item, rel, size, md5, sha1):
                ok += 1
                extract_one(store, item, rel, log)
                if not here:
                    log(f"[{i}/{len(planned)}] {item}/{rel} ({size} bytes)")
            else:
                failed += 1
            done_bytes += size
        log(f"fetch: {ok} good, {failed} failed")
        return 1 if failed else 0
    if a.cmd == "extract":
        for item_dir in sorted((store / "zips").glob("*")):
            for z in sorted(item_dir.rglob("*")):
                if z.is_file() and z.suffix.lower() == ".zip":
                    extract_one(store, item_dir.name, z.relative_to(item_dir), log, a.again)
        return 0
    if a.cmd == "status":
        zips = [z for z in (store / "zips").rglob("*") if z.is_file() and z.suffix.lower() == ".zip"]
        parts = list((store / "zips").rglob("*.part"))
        movies = [m for m in (store / "x").rglob("*") if m.suffix.lower() in MOVIES]
        print(f"store: {store}")
        print(f"zips: {len(zips)} ({sum(z.stat().st_size for z in zips)} bytes), partial: {len(parts)}")
        print(f"movies extracted: {len(movies)}")
        for name in ("index.json", "baseline.json"):
            p = store / name
            print(f"{name}: {'present' if p.exists() else 'absent'}")
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
