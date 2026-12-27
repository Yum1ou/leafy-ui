"""Merge the overlapping contours of an icon font, in place.

Google's filled instances are made of an outline, its hole and a patch over
the hole; drawn with antialiasing the seams show as a dashed line inside the
icon. Needs fontTools and skia-pathops: python merge.py FONT.ttf...
"""
import sys

import pathops
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

for path in sys.argv[1:]:
    font = TTFont(path)
    glyphs, table, changed = font.getGlyphSet(), font["glyf"], 0
    for name in font.getGlyphOrder():
        shape = pathops.Path()
        glyphs[name].draw(shape.getPen(glyphSet=glyphs))
        before = len(list(shape.contours))
        if before < 2:
            continue
        shape.simplify(fix_winding=True, keep_starting_points=False)
        out = pathops.Path()
        pen = out.getPen()
        for c in shape.contours:
            x0, y0, x1, y1 = c.bounds
            # What is left of a seam: thinner than a sixtieth of the icon.
            size = max(x1 - x0, y1 - y0)
            if abs(c.area) > 16 * size:
                c.draw(pen)
        ttpen = TTGlyphPen(None)
        out.draw(ttpen)
        table[name] = ttpen.glyph()
        table[name].recalcBounds(table)
        font["hmtx"][name] = (font["hmtx"][name][0], table[name].xMin if table[name].numberOfContours else 0)
        changed += len(list(out.contours)) != before
    font.save(path)
    print(path, changed, "glyphs changed")
