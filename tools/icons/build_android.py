# Builds LeafyAndroid.ttf: the Android 17 status bar Wi-Fi (AOSP
# SettingsLib ic_wifi_3.xml from android17-release, Apache-2.0) as three
# glyphs on one 16.21x12 grid: outer arc, inner arc, dot, drawn on top of
# each other (an unlit part at 45 % alpha, as ic_wifi_0..2). And SystemUI's
# auto-rotate tile (vd_autorotate.xml, 24x24) where qs_auto_rotate_icon_on
# (U+E003, tilted) and _off (U+E004, upright) end. Needs skia-pathops.
import math, re, sys
import pathops
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.reverseContourPen import ReverseContourPen
from fontTools.svgLib.path import parse_path

src = open('ic_wifi_3.xml').read()
paths = re.findall(r'android:pathData="([^"]+)"', src)
assert len(paths) == 3, len(paths)
inner, outer, dot = paths
U = 100  # font units per viewport unit; the grid is 16.21 x 12
names = ['.notdef', 'wifi_outer', 'wifi_inner', 'wifi_dot']
glyphs = {}
empty = TTGlyphPen(None); glyphs['.notdef'] = empty.glyph()
for name, d in zip(names[1:], [outer, inner, dot]):
    pen = TTGlyphPen(None)
    # SVG y grows down, font y grows up; flipping reverses the winding.
    # The grid's top (y 0) sits at the ascent (12 units = 1200).
    t = TransformPen(ReverseContourPen(Cu2QuPen(pen, max_err=0.5)), (U, 0, 0, -U, 0, 12 * U))
    parse_path(d, t)
    glyphs[name] = pen.glyph()
# ---- auto-rotate: its trimmed outline and two arrow heads, as strokes ----
def polyline(d):
    pts, cur = [], None
    class P:
        def moveTo(self, p): pts.append(p)
        def lineTo(self, p):
            a = pts[-1]
            pts.extend((a[0] + (p[0] - a[0]) * i / 24, a[1] + (p[1] - a[1]) * i / 24) for i in range(1, 25))
        def curveTo(self, b, c, e):
            a = pts[-1]
            for i in range(1, 25):
                t = i / 24; u = 1 - t
                pts.append(tuple(u**3 * a[k] + 3*u*u*t * b[k] + 3*u*t*t * c[k] + t**3 * e[k] for k in (0, 1)))
        def closePath(self): self.lineTo(pts[0])
        def endPath(self): pass
    parse_path(d, P())
    return pts

def trim(pts, start, end, offset):
    at = [0.0]
    for a, b in zip(pts, pts[1:]):
        at.append(at[-1] + math.dist(a, b))
    total = at[-1]
    def point(l):
        for i in range(1, len(at)):
            if l <= at[i]:
                k = (l - at[i-1]) / max(at[i] - at[i-1], 1e-9)
                return tuple(pts[i-1][j] + (pts[i][j] - pts[i-1][j]) * k for j in (0, 1))
        return pts[-1]
    n = 96
    return [point(((start + (end - start) * i / n + offset) % 1.0) * total) for i in range(n + 1)]

box = re.search(r'pathData="([^"]+Z)"', open('vd_autorotate.xml').read()).group(1)
def arrow(x, y, deg):
    a = math.radians(deg); c, s = math.cos(a), math.sin(a)
    return [(x + px * c - py * s, y + px * s + py * c) for px, py in [(0, -5.492), (0, 0), (5.539, 0)]]
lines = [trim(polyline(box), .55, .91, 0), trim(polyline(box), 0, .393, .02), arrow(38.786, 42.656, -135), arrow(25.4375, 21.34, 45)]
for name, deg in [('rotate_on', -45), ('rotate_off', 0)]:
    a = math.radians(deg); c, s = math.cos(a), math.sin(a)
    whole = pathops.Path()
    for line in lines:
        one = pathops.Path(); pen = one.getPen()
        out = []
        for x, y in line:
            x, y = x - 32, y - 32
            x, y = (x * c - y * s) * .726 + 12, (x * s + y * c) * .726 + 12
            # The em is 1200 on 24 units.
            out.append((x * 50, 1200 - y * 50))
        pen.moveTo(out[0])
        for p in out[1:]: pen.lineTo(p)
        pen.endPath()
        one.stroke(3 * .726 * 50, pathops.LineCap.ROUND_CAP, pathops.LineJoin.ROUND_JOIN, 4)
        one.convertConicsToQuads()
        whole.addPath(one)
    whole.convertConicsToQuads()
    whole.simplify(fix_winding=True)
    pen = TTGlyphPen(None)
    whole.draw(Cu2QuPen(pen, max_err=0.5))
    names.append(name); glyphs[name] = pen.glyph()

# ---- battery saver (path_battery_saver_on in values/strings.xml) ----
d = 'M44 28.25 C46,28.25 47,29.25 47,30.5 L47,33.5 C47,34.75 46,35.75 44.75,35.75 L44,35.75 L44,39.13 C44,40.75 42.63,42.13 41,42.13 L20,42.13 C18.38,42.13 17,40.75 17,39.13 L17,24.88 C17,23.25 18.38,21.88 20,21.88 L41,21.88 C42.63,21.88 44,23.25 44,24.88 Z M31.94 33.5 L35.69,33.5 L35.69,30.5 L31.94,30.5 L31.94,26.75 L28.94,26.75 L28.94,30.5 L25.19,30.5 L25.19,33.5 L28.94,33.5 L28.94,37.25 L31.94,37.25 Z'
d = d.replace('M44 28.25 C46,28.25', 'M44 28.25 L44.75,28.25 C46,28.25')
saver = pathops.Path(fillType=pathops.FillType.EVEN_ODD)
k = .79 * 50
parse_path(d, TransformPen(saver.getPen(), (k, 0, 0, -k, 600 - 32 * k, 600 + 32 * k)))
saver.simplify(fix_winding=True)
pen = TTGlyphPen(None)
saver.draw(Cu2QuPen(pen, max_err=0.5))
names.append('saver'); glyphs['saver'] = pen.glyph()

# ---- Wi-Fi off (ic_signal_wifi_off.xml, 960x960) ----
d = re.search(r'pathData="([^"]+)"', open('ic_signal_wifi_off.xml').read()).group(1)
off = pathops.Path()
parse_path(d, TransformPen(off.getPen(), (1.25, 0, 0, -1.25, 0, 1200)))
off.simplify(fix_winding=True)
pen = TTGlyphPen(None)
off.draw(Cu2QuPen(pen, max_err=0.5))
names.append('no_wifi'); glyphs['no_wifi'] = pen.glyph()

# ---- battery with a bolt or a plus over its end (BatteryGlyph.kt,
# UnifiedBattery.kt): the mark overlaps the 24x13 body by a fifth of its
# width, and a gap one unit wide is cut around it. 24 units per em.
BOLT = "M7.672,3.375L4.302,3.375L5.038,0.563C5.113,0.281 4.91,0 4.633,0C4.515,0 4.398,0.056 4.324,0.146L0.09,5.051C-0.102,5.276 0.047,5.625 0.335,5.625L3.705,5.625L2.969,8.438C2.895,8.719 3.097,9 3.374,9C3.492,9 3.609,8.944 3.684,8.854L7.917,3.949C8.109,3.724 7.96,3.375 7.672,3.375Z"
PLUS = "M4.248,0C4.745,0 5.148,0.403 5.148,0.9V3.35H7.6C8.097,3.35 8.5,3.753 8.5,4.25C8.5,4.747 8.097,5.149 7.6,5.149H5.148V7.6C5.148,8.097 4.745,8.5 4.248,8.5C3.751,8.5 3.349,8.097 3.349,7.6V5.149H0.9C0.403,5.149 0,4.747 0,4.25C0,3.753 0.403,3.35 0.9,3.35H3.349V0.9C3.349,0.403 3.751,0 4.248,0Z"
k = 50
for name, d, w, h in [('bolt', BOLT, 8, 9), ('plus', PLUS, 8.5, 8.5)]:
    at = (k, 0, 0, -k, (24 - .2 * w) * k, 1200 - (13 - h) / 2 * k)
    mark, gap, body = pathops.Path(), pathops.Path(), pathops.Path()
    parse_path(d, TransformPen(mark.getPen(), at))
    parse_path(d, TransformPen(gap.getPen(), at))
    gap.stroke(2 * k, pathops.LineCap.ROUND_CAP, pathops.LineJoin.MITER_JOIN, 4)
    gap.convertConicsToQuads()
    parse_path('M4,0H20C22.209,0 24,1.791 24,4V9C24,11.209 22.209,13 20,13H4C1.791,13 0,11.209 0,9V4C0,1.791 1.791,0 4,0Z', TransformPen(body.getPen(), (k, 0, 0, -k, 0, 1200)))
    body = pathops.op(pathops.op(body, gap, pathops.PathOp.DIFFERENCE), mark, pathops.PathOp.DIFFERENCE)
    for n, p in [('body_' + name, body), (name, mark)]:
        p.simplify(fix_winding=True)
        pen = TTGlyphPen(None)
        p.draw(Cu2QuPen(pen, max_err=0.5))
        names.append(n); glyphs[n] = pen.glyph()

fb = FontBuilder(1200, isTTF=True)
fb.setupGlyphOrder(names)
fb.setupCharacterMap({0xE000 + i: n for i, n in enumerate(names[1:])})
fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics({n: (1200 if not n.startswith('wifi_') else round(16.21 * U), 0) for n in names})
fb.setupHorizontalHeader(ascent=1200, descent=0)
fb.setupNameTable({'familyName': 'LeafyAndroid', 'styleName': 'Regular'})
fb.setupOS2(sTypoAscender=1200, sTypoDescender=0, usWinAscent=1200, usWinDescent=0)
fb.setupPost()
fb.save(sys.argv[1])
print('ok', sys.argv[1])
