#!/usr/bin/env python3
"""Generate win_fonts.bin: the GDI text metrics of the Windows fonts 3DMM text boxes use.

3DMM lays text boxes out with GDI (kauai/SRC/RTXT2.CPP); how long a credits box scrolls
depends on the exact pixel widths and heights of Comic Sans MS, Arial, Times New Roman and
Courier New. The fonts are not redistributable, so only their metrics are kept: for each
face, the advance widths of the cp1252 characters (font units, and the hinted pixel widths
of the `hdmx` table where it has them) and the `VDMX` ascent/descent per pixel size, which
GDI uses for tmAscent/tmDescent.

Usage (needs fontTools and the TrueType core fonts, e.g. extracted from the "core fonts
for the web" installers comic32.exe, arial32.exe, times32.exe and courie32.exe):

    python3 gen_win_fonts.py DIR_WITH_TTFS > win_fonts.bin

Format (little endian):
    "MMWF" u16 version=1 u16 nchars u16 nfaces
    u16 chars[nchars]                         (Unicode of cp1252 0x20..0xFF)
    per face:
        u8 family (0 Comic Sans MS, 1 Arial, 2 Times New Roman, 3 Courier New)
        u8 style  (bit 0 bold, bit 1 italic)
        u16 units_per_em, u16 win_ascent, u16 win_descent, u16 external_leading
        u16 default_advance                    (glyph 0, font units)
        u16 advances[nchars]                   (font units; 0 = not in the font)
        u8 vdmx[256][2]                        (yMax, -yMin by ppem; 0,0 = none)
        u8 nhdmx, then nhdmx x (u8 ppem, u8 widths[nchars])
"""
import os
import struct
import sys

from fontTools.ttLib import TTFont

FACES = [
    (0, 0, "Comic.TTF"), (0, 1, "Comicbd.TTF"),
    (1, 0, "Arial.TTF"), (1, 1, "Arialbd.TTF"), (1, 2, "Ariali.TTF"), (1, 3, "Arialbi.TTF"),
    (2, 0, "Times.TTF"), (2, 1, "Timesbd.TTF"), (2, 2, "Timesi.TTF"), (2, 3, "Timesbi.TTF"),
    (3, 0, "cour.ttf"), (3, 1, "courbd.ttf"), (3, 2, "couri.ttf"), (3, 3, "courbi.ttf"),
]


def main():
    src = sys.argv[1]
    chars = []
    for b in range(0x20, 0x100):
        try:
            chars.append(ord(bytes([b]).decode("cp1252")))
        except UnicodeDecodeError:
            pass
    out = bytearray(b"MMWF")
    out += struct.pack("<HHH", 1, len(chars), len(FACES))
    out += struct.pack(f"<{len(chars)}H", *chars)
    for fam, style, name in FACES:
        f = TTFont(os.path.join(src, name))
        upem = f["head"].unitsPerEm
        os2 = f["OS/2"]
        hhea = f["hhea"]
        ext = max(0, hhea.lineGap - ((os2.usWinAscent + os2.usWinDescent) - (hhea.ascent - hhea.descent)))
        cmap = f.getBestCmap()
        hmtx = f["hmtx"]
        glyphs = [cmap.get(c) for c in chars]
        out += struct.pack("<BBHHHHH", fam, style, upem, os2.usWinAscent, os2.usWinDescent, ext,
                           hmtx[f.getGlyphOrder()[0]][0])
        out += struct.pack(f"<{len(chars)}H", *[hmtx[g][0] if g else 0 for g in glyphs])
        vdmx = [(0, 0)] * 256
        if "VDMX" in f:
            ratios = f["VDMX"].ratRanges
            # The 1:1 aspect ratio group (xRatio 0 matches any ratio).
            gi = next((r["groupIndex"] for r in ratios
                       if r["xRatio"] == 0
                       or (r["xRatio"] == 1 and r["yStartRatio"] <= 1 <= r["yEndRatio"])), 0)
            for ppem, (ymax, ymin) in f["VDMX"].groups[gi].items():
                if 0 < ppem < 256:
                    vdmx[ppem] = (max(0, min(255, ymax)), max(0, min(255, -ymin)))
        for a, d in vdmx:
            out += struct.pack("<BB", a, d)
        hdmx = f["hdmx"].hdmx if "hdmx" in f else {}
        ppems = sorted(p for p in hdmx if 0 < p < 256)
        out += struct.pack("<B", len(ppems))
        for p in ppems:
            out += struct.pack("<B", p)
            out += bytes(min(255, hdmx[p][g]) if g else 0 for g in glyphs)
    sys.stdout.buffer.write(out)


if __name__ == "__main__":
    main()
