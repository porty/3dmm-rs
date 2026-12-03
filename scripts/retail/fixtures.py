#!/usr/bin/env python3
"""Make the movies of the retail check (docs/retail-testing.md) with mmedit.

  fixtures.py OUT_DIR --content DIR [--samples DIR] [--tools target/release]

--content is a retail product directory (the disc's 3DMOVIE). With --samples, every sample is
also opened, has all of its scenes written again by us, and is saved as re-NAME.3mm.
Broken copies of the "paths" movie (bad-*.3mm) show how retail reports a damaged file."""

import argparse
import json
import math
import pathlib
import struct
import subprocess

REPO = pathlib.Path(__file__).resolve().parent.parent.parent

# OUT, OUT2, WAV and MIDFILE are replaced by paths. One movie per editor feature.
SCRIPTS = {
    "scenes": '''
new "Scenes"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 12
scene cam 0 3 --frame 5
scene cam 0 5 --frame 9
scene transition 0 fade-black
scene add --bkgd "HH-Interior Background" --cam 2
scene extend 1 8
scene pause 1 4 sound
scene transition 1 dissolve
scene add --bkgd "AD-Landscape Background" --cam 0
scene extend 2 8
scene transition 2 fade-white
scene add --bkgd "GE-Black Background" --cam 1
scene extend 3 5
scene move 3 1
scene dup 0
save OUT
''',
    # A pause for a click in scene 1, then another background in scene 2, so that one can
    # see whether a click ended the pause (retail's Studio covers the stage while playing).
    "pause-click": '''
new "Click"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 10
scene pause 0 4 click
scene add --bkgd "HH-Interior Background" --cam 2
scene extend 1 10
save OUT
''',
    # The same without the pause: the control, which goes on to scene 2.
    "pause-none": '''
new "No pause"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 10
scene add --bkgd "HH-Interior Background" --cam 2
scene extend 1 10
save OUT
''',
    "actors": '''
new "Actors"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 40
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
actor costume 0 0 --cmid 8
actor add 0 Cube --frame 5 --at 2,-15
actor size 0 1 1.5
actor stretch 0 1 1 2 0.5
actor rotate 0 1 --y 45
actor rotate 0 1 --x 10 --hold --frame 8
actor freeze 0 0 --frame 10
actor unfreeze 0 0 --frame 12
actor exit 0 1 --frame 20
actor enter 0 1 --frame 25 --point 0
actor normalize 0 1 --frame 25
actor cut 0 1 --frame 30
actor add 0 "S'kelly" --frame 3 --at 230,-14
actor add 0 Cube --frame 14 --at 230,14
actor costume 0 3 --material 25346 --set 0
actor rename 0 Charles
scene chop 0 35
save OUT
''',
    "paths": '''
new "Paths"
scene add --bkgd "MY-Street Background" --cam 1
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
actor path record 0 0 --to 0,15 --to 10,15@2 --relative
actor path move 0 0 1,0,1 --frame 3
actor path move 0 0 -2,0 --subroute
actor path tweak 0 0 0,2,0 --frame 4 --ground
actor path record 0 0 --to -10,0 --relative --frame 6
actor path mouse 0 0 --at 0:0,0,0 --at 200:4,0,0 --at 400:8,0,0 --at 600:12,0,0 --relative --frame 9
actor add 0 Hiro --frame 1 --at -15,0
actor action 0 1 "Walk Slowly"
actor path record 0 1 --to 0,-12 --to 12,-12 --relative
actor path record 0 1 --to 4,2 --to 0,6 --relative --rejoin --frame 3
actor path fill 0 1 --cels 2 --frame 2
actor path move 0 1 4,0,0 --subroute --orient
save OUT
''',
    "sounds": '''
new "Sounds"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 40
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
sound add 0 "funny moment 1" --loop
sound add 0 "baby laugh" --frame 5
sound add 0 "balloon blast 1" --frame 5 --queue
sound volume 0 effect 40 --frame 5
sound add 0 "balloon creak" --actor 0 --frame 12
sound add 0 "balloon blast 2" --actor 0 --match --frame 16
scene pause 0 8 sound
save OUT
''',
    # One imported sound each, so that what is heard can only be that sound.
    "import-adpcm": '''
new "ADPCM"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 20
sound add 0 --wav WAV --name "Tone" --frame 4
scene pause 0 5 sound
save OUT
''',
    "import-pcm": '''
new "PCM"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 20
sound import WAV --name "Tone" --pcm
sound add 0 "Tone" --frame 4
scene pause 0 5 sound
save OUT
''',
    "import-actor": '''
new "Actor sound"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 20
actor add 0 Charlie --frame 1
sound import WAV --name "Tone"
sound add 0 "Tone" --actor 0 --frame 4
save OUT
''',
    "import-midi": '''
new "MIDI"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 30
sound import MIDFILE --name "Scale"
sound add 0 "Scale" --frame 1
save OUT
''',
    "text": '''
new "Text"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 30
text add 0 "Once upon a time\\nin a street" --frame 1
text format 0 0 --bold --italic --range 0..4
text format 0 0 --size 24 --color 35 --range 5..9
text format 0 0 --font Arial --range 18..20
text align 0 0 center --range 18..18
text move 0 0 20,20,300,150
text background 0 0 15
text add 0 "The End" --credits --frame 10
text set 0 1 "The End\\n\\nThanks for watching" --frame 10
text hide 0 0 20
text add 0 "gone" --frame 5
text del 0 2
save OUT
''',
    # An actor that is elsewhere at every frame, and a box shown for frames 10 to 14.
    "text-timing": '''
new "Text timing"
scene add --bkgd "MY-Street Background" --cam 1
actor add 0 Charlie --frame 1 --at -12,-5
actor action 0 0 "Walk Slowly"
actor path record 0 0 --to 24,0 --relative
text add 0 "Now" --frame 10
text move 0 0 20,20,120,80
text background 0 0 15
text hide 0 0 15
save OUT
''',
    "text3d": '''
new "Words"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 20
actor text3d add 0 "Hello World" --frame 1
actor text3d add 0 Arch --shape arch --font Placard --material 25346 --frame 2 --at 0,-10
actor action 0 1 "word rotate Y"
actor text3d edit 0 0 --text "Goodbye" --shape circle-y --frame 3
actor text3d edit 0 1 --material 25349
actor path move 0 2 0,5,0 --subroute
save OUT
''',
    "clip": '''
new "From"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 30
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
actor path record 0 0 --to 0,15 --relative
text add 0 --frame 1
text set 0 0 "Hello"
sound import WAV --name "Tone"
sound add 0 "Tone" --actor 0 --frame 4
actor text3d add 0 "Hi" --frame 2 --at 0,-10
copy actor 0 0 --frame 2
paste --frame 5 --place 3,3
copy path 0 0 --frame 1
paste --frame 6 --onto 2
copy text 0 0
paste --frame 3
cut actor 0 2 --frame 8
save OUT
copy scene 0
new "To"
scene add --bkgd "HH-Interior Background"
paste
copy actor 1 1 --frame 2
paste --scene 0 --frame 1 --place 0,0
scene chop-back 1 4
save OUT2
''',
}


def tone(path):
    """2 s of a 440 Hz tone, 22 050 Hz 16-bit stereo, so that the import must convert it."""
    n = 2 * 22050
    data = b"".join(struct.pack("<hh", v, v) for v in
                    (int(20000 * math.sin(2 * math.pi * 440 * i / 22050)) for i in range(n)))
    fmt = struct.pack("<HHIIHH", 1, 2, 22050, 88200, 4, 16)
    path.write_bytes(b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVEfmt " +
                     struct.pack("<I", 16) + fmt + b"data" + struct.pack("<I", len(data)) + data)


def scale(path):
    """A C major scale of eight quarter notes, two a second."""
    track = b"\0\xff\x51\x03\x07\xa1\x20" + b"\0\xc0\x00"
    for note in (60, 62, 64, 65, 67, 69, 71, 72):
        track += bytes((0, 0x90, note, 100, 96, 0x80, note, 0))
    track += b"\0\xff\x2f\0"
    path.write_bytes(b"MThd" + struct.pack(">IHHH", 6, 0, 1, 96) + b"MTrk" +
                     struct.pack(">I", len(track)) + track)


def broken(out, mmchunk):
    """Damaged copies of paths.3mm, to see how retail refuses each."""
    src = out / "paths.3mm"
    data = src.read_bytes()
    (out / "bad-truncated.3mm").write_bytes(data[:len(data) // 2])
    (out / "bad-header.3mm").write_bytes(bytes(32) + data[32:])
    work = out / "bad-work"

    def patched(name, ctg, edit):
        subprocess.run([mmchunk, "extract", src, "-o", work / name], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for f in sorted((work / name / ctg).iterdir())[:1]:
            f.write_bytes(edit(bytearray(f.read_bytes())))
        subprocess.run([mmchunk, "pack", work / name, "-o", out / f"bad-{name}.3mm"], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def put(at, value):
        def edit(b):
            b[at:at + 4] = struct.pack("<I", value)
            return b
        return edit

    # ACTF: the template's TAG (sid, pcrf, ctg, cno) is at byte 28.
    patched("template", "ACTR", put(40, 0x7777))
    patched("source", "ACTR", put(28, 999))
    # An actor's event list and path filled with junk of the same length.
    patched("events", "GGAE", lambda b: bytearray(b[:8]) + bytearray(0xA5 for _ in b[8:]))
    patched("path", "PATH", lambda b: bytearray(b[:8]) + bytearray(0x5A for _ in b[8:]))
    print("broken: ok")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", type=pathlib.Path)
    ap.add_argument("--content", required=True)
    ap.add_argument("--samples", type=pathlib.Path)
    ap.add_argument("--tools", type=pathlib.Path, default=REPO / "target/release")
    ap.add_argument("--only", action="append")
    a = ap.parse_args()
    a.out = a.out.resolve()
    a.out.mkdir(parents=True, exist_ok=True)
    tone(a.out / "tone.wav")
    scale(a.out / "scale.mid")
    mmedit = a.tools / "mmedit"

    def run(name, text):
        for word, file in (("OUT2", f"{name}2.3mm"), ("OUT", f"{name}.3mm"), ("WAV", "tone.wav"),
                           ("MIDFILE", "scale.mid")):
            text = text.replace(word, f'"{a.out / file}"')
        script = a.out / f"{name}.txt"
        script.write_text(text)
        r = subprocess.run([mmedit, "--content", a.content, "run", script],
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        print(f"{name}: {'ok' if r.returncode == 0 else r.stdout}")

    for name, text in SCRIPTS.items():
        if not a.only or name in a.only:
            run(name, text)
    if not a.only or "broken" in a.only:
        broken(a.out, a.tools / "mmchunk")
    if a.samples:
        for f in sorted(a.samples.iterdir()):
            if f.suffix.lower() != ".3mm" or a.only:
                continue
            info = json.loads(subprocess.run([a.tools / "mmmovie", "dump", "--json", f],
                                             stdout=subprocess.PIPE, check=True).stdout)
            # Changing a scene's transition and setting it back writes the scene anew, unchanged.
            edits = "".join(f"scene transition {k} {'dissolve' if s['transition'] == 'cut' else 'cut'}\n"
                            f"scene transition {k} {s['transition']}\n"
                            for k, s in enumerate(info["scenes"]))
            run("re-" + f.stem.lower(), f'open "{f.resolve()}"\n{edits}save OUT\n')


if __name__ == "__main__":
    main()
