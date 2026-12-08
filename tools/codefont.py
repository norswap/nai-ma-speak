"""Writes the code font: a font in which a character's glyph spells its code point in blocks.

The game draws some chat that it keeps from addons. The addon has it drawn in this font
(addon/NaiMaSpeak/Block.lua), and the companion reads it off the screen exactly, with no
guessing at letter shapes (companion/src/block.rs).

A glyph is a square of 6 by 6 blocks:

    B d d d d .     B: the bar, lit in every glyph, by which a glyph is found
    B d d d d .     d: the code point's 16 bits, highest first, row by row
    B d d d d .     c: two check bits for the high byte, then two for the low byte
    B d d d d .     .: always dark, the gap to the next glyph and the next row
    . c c c c .
    . . . . . .

Only the Basic Multilingual Plane is covered, which holds all that chat is written in.
A character without a glyph shows every data bit lit with the check bits dark, which no
code point gives.

    python3 tools/codefont.py addon/NaiMaSpeak/Code.ttf

Needs fontTools. The same sources give the same file.
"""

import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables.ttProgram import Program

UNIT = 100  # font units per block
CELL = 6  # blocks per glyph side
WRITTEN = 3878628574  # the date the font says it was made


def check(byte):
    """Two bits that change with any single bit of the byte; never both dark for 0."""
    ones = lambda value: bin(value).count("1") & 1
    return 1 ^ ones(byte & 0xAA), 1 ^ ones(byte & 0x55)


def half(byte, low):
    """The lit cells (column, row) a byte gives its half of a glyph, rows from the top."""
    first = 2 if low else 0
    cells = [(1 + i % 4, first + i // 4) for i in range(8) if byte >> (7 - i) & 1]
    cells += [((3 if low else 1) + i, 4) for i, bit in enumerate(check(byte)) if bit]
    return cells


def drawn(cells, bar):
    """A glyph of these lit cells, with the bar or without, and its left edge."""
    pen = TTGlyphPen(None)
    boxes = [(0, 1, 1, 5)] if bar else []
    # One box for each run of lit cells in a row.
    for row in range(5):
        columns = sorted(c for c, r in cells if r == row)
        while columns:
            end = 1
            while end < len(columns) and columns[end] == columns[0] + end:
                end += 1
            boxes.append((columns[0], 4 - row, columns[0] + end, 5 - row))
            columns = columns[end:]
    for left, bottom, right, top in boxes:
        pen.moveTo((left * UNIT, bottom * UNIT))
        pen.lineTo((left * UNIT, top * UNIT))
        pen.lineTo((right * UNIT, top * UNIT))
        pen.lineTo((right * UNIT, bottom * UNIT))
        pen.closePath()
    return pen.glyph(), min(box[0] for box in boxes) * UNIT


def write(path):
    # A glyph is put together from two parts, one per byte, so the file stays small.
    # The high byte's part carries the bar.
    glyphs, bearings = {}, {}
    glyphs[".notdef"], bearings[".notdef"] = drawn([(c, r) for c in range(1, 5) for r in range(4)], True)
    for byte in range(256):
        for low in (False, True):
            name = ("l%02X" if low else "h%02X") % byte
            glyphs[name], bearings[name] = drawn(half(byte, low), not low)
    parts = dict(glyphs)
    # All of the plane but control codes, surrogates and the two that are no characters.
    codes = [*range(0x20, 0x7F), *range(0xA0, 0xD800), *range(0xE000, 0xFFFE)]
    for code in codes:
        pen = TTGlyphPen(parts)
        pen.addComponent("h%02X" % (code >> 8), (1, 0, 0, 1, 0, 0))
        pen.addComponent("l%02X" % (code & 0xFF), (1, 0, 0, 1, 0, 0))
        glyphs["u%04X" % code], bearings["u%04X" % code] = pen.glyph(), 0

    side = CELL * UNIT
    font = FontBuilder(unitsPerEm=side, isTTF=True)
    font.setupGlyphOrder(list(glyphs))
    font.setupCharacterMap({code: "u%04X" % code for code in codes})
    font.setupGlyf(glyphs)
    font.setupHorizontalMetrics({name: (side, bearings[name]) for name in glyphs})
    font.setupHorizontalHeader(ascent=5 * UNIT, descent=-UNIT)
    font.setupNameTable({"familyName": "Nai Ma Speak Code", "styleName": "Regular"})
    font.setupOS2(sTypoAscender=5 * UNIT, sTypoDescender=-UNIT, sTypoLineGap=0,
                  usWinAscent=5 * UNIT, usWinDescent=UNIT)
    font.setupPost(keepGlyphNames=False)
    # A font without any instructions may have its outlines "improved" by a drawing
    # library's automatic hinting, which moves the blocks' edges about. A program, even
    # one that does nothing, has the outlines drawn as they are.
    font.font["prep"] = newTable("prep")
    font.font["prep"].program = Program()
    font.font["prep"].program.fromAssembly(["PUSHB[ ] 0", "SCANCTRL[ ]"])
    font.font["maxp"].maxStackElements = 8
    # A fixed date, in seconds since 1904, so that the file only changes when its glyphs do.
    font.font["head"].created = font.font["head"].modified = WRITTEN
    font.font.recalcTimestamp = False
    font.save(path)


if __name__ == "__main__":
    write(sys.argv[1])
