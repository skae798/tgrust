"""Build the original Pult outline supplement. Run with Python and fontTools."""
from math import cos, sin, pi, hypot
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

# Each design uses a 100-unit square. Lines have round caps and joins.
def polygon(points):
    points = [(round(260 + x * 20.8), round(1735 - y * 20.8)) for x, y in points]
    if sum(x * v - y * u for (x, y), (u, v) in zip(points, points[1:] + points[:1])) > 0:
        points.reverse()
    pen.moveTo(points[0])
    for p in points[1:]:
        pen.lineTo(p)
    pen.closePath()


def ring(x, y, r, start=0, end=360, width=4):
    a, b = start * pi / 180, end * pi / 180
    n = max(4, round((b - a) * r / 4))
    angles = [a + (b - a) * i / n for i in range(n + 1)]
    polygon([(x + radius * cos(t), y + radius * sin(t))
             for radius, arc in [(r + width/2, angles), (r - width/2, angles[::-1])]
             for t in arc])


def dot(x, y, r):
    polygon([(x + r*cos(i*pi/10), y + r*sin(i*pi/10)) for i in range(20)])


def line(*coords, width=4):
    pairs = list(zip(coords[::2], coords[1::2]))
    for (x, y), (u, v) in zip(pairs, pairs[1:]):
        k = width / (2 * hypot(u-x, v-y))
        a, b = k*(y-v), k*(u-x)
        polygon([(x+a,y+b), (u+a,v+b), (u-a,v-b), (x-a,y-b)])
    for x, y in pairs:
        dot(x, y, width/2)


def draw(c):
    if c == "🫩":
        ring(50, 50, 47)
        for x in (30, 70):
            line(x-13, 38, x+13, 38)
            polygon([(x-7,38),(x+7,38),(x+6,46),(x+3,49),(x-3,49),(x-6,46)])
            ring(x, 42, 15, 25, 155, 3)
        ring(50, 87, 18, 215, 325)
    elif c == "🫪":
        ring(50, 50, 46)
        for x in (29, 71):
            ring(x, 42, 18)
            dot(x, 42, 6)
        line(45, 71, 55, 71)
    elif c == "🪾":
        line(38,95,46,84,50,59,50,31,44,21,44,6, width=6)
        line(62,95,54,84,50,59, width=6)
        line(50,58,27,41,24,22,14,12)
        line(28,42,9,37,4,30)
        line(24,24,32,12)
        line(50,46,70,30,76,9)
        line(68,32,86,26,92,16)
        line(51,68,75,54,82,40)
        line(75,55,92,50)
        line(43,72,22,61,13,50)
        line(50,32,58,17)
        line(28,96,72,96)
    elif c == "🫜":
        line(12,90,21,72,18,56,22,43,32,34,48,31,63,38,70,52,66,68,55,78,34,82,12,90)
        line(9,96,15,88)
        line(21,55,31,59)
        line(41,80,40,71)
        line(61,36,58,17,66,4,75,12,71,23,61,36)
        line(67,41,80,28,93,26,97,35,86,43,67,41)
        line(35,42,44,40)
    elif c == "🫆":
        for r in (44,34,24,14):
            ring(50,49,r,182,360)
        line(50,48,49,67,43,82,35,93)
        line(36,49,35,63,29,76,22,83)
        line(26,49,24,61,14,72)
        line(16,49,13,57,7,61)
        line(64,49,64,64,60,80,51,96)
        line(74,49,74,66,69,90)
        line(84,49,84,65,81,78)
        line(94,49,94,61)
    elif c == "🪏":
        line(62,22,80,4,96,20,78,38,68,36,62,30,62,22)
        line(65,35,34,66, width=7)
        line(40,47,54,61,27,89,6,95,10,73,40,47)
    elif c == "🪉":
        line(7,12,25,7,42,12,60,24,76,25,92,18,55,89,48,94,37,91,7,12, width=6)
        for i in range(4):
            line(29+i*12,15+min(i*6,10),29+i*12,min(80,54+i*24,91-(i-2)*22),width=3)
    elif c == "🪊":
        line(9,38,64,38,80,27,91,19,91,60,77,51,64,46,18,46,10,54,10,64,18,72,63,72,71,64,71,59,65,55,33,55)
        line(33,50,33,61)
        line(48,46,48,72)
        line(7,33,7,43)
    elif c == "🪎":
        line(6,45,6,28,12,19,22,15,78,15,89,19,94,28,94,82,6,82,6,45,94,45)
        for x in (20,80):
            line(x,16,x,82,width=7)
        polygon([(39,43),(61,43),(61,59),(50,66),(39,59)])
        line(6,73,94,73)
    elif c == "🛘":
        line(4,7,29,9,43,44,66,78,95,91,5,91,4,7)
        for x,y,r in [(56,17,9),(85,43,10),(64,55,6),(86,72,5)]:
            ring(x,y,r)
    elif c == "🫍":
        polygon([(2,52),(5,38),(19,28),(36,25),(51,7),(53,28),(71,44),(84,48),(92,36),(99,35),(94,54),(98,69),(88,65),(78,56),(57,57),(46,53),(32,46),(18,48)])
        line(4,53,17,64,29,67,41,83,51,87,49,73,63,68,78,56)
        line(17,38,24,35, width=3)
    elif c == "🫈":
        line(6,89,9,59,18,34,28,17,45,6,62,9,77,23,89,55,94,89,78,81,68,93,51,86,38,95,24,81,6,89)
        line(20,62,29,39,38,44,50,32,59,44,69,40,80,62)
        dot(38,56,5)
        dot(62,56,5)
        line(44,70,56,70)
    elif c == "🫯":
        line(8,47,17,36,14,21,32,23,42,10,55,19,79,8,76,29,93,42,82,57,94,75,71,74,64,91,46,80,26,89,24,70,5,68,13,56,8,47)
        line(32,50,45,51,41,34,65,46,52,50,55,67,32,50)
    elif c == "🫟":
        polygon([(9,30),(39,36),(33,5),(52,31),(85,16),(69,42),(95,61),(60,60),(54,96),(41,66),(14,82),(27,53)])
        for x,y,r in [(9,56,5),(20,15,5),(80,76,6),(90,33,4),(58,9,5)]:
            dot(x,y,r)


chars = "🫩🫪🪾🫜🫆🪏🪉🪊🪎🛘🫍🫈🫯🫟"
names = {ord(c): f"u{ord(c):X}" for c in chars}
font = FontBuilder(2048, isTTF=True)
font.setupGlyphOrder([".notdef", *names.values()])
font.setupCharacterMap(names)
glyphs = {".notdef": TTGlyphPen(None).glyph()}
for c in chars:
    pen = TTGlyphPen(None)
    draw(c)
    glyph = pen.glyph()
    glyph.flags[0] |= 0x40  # OVERLAP_SIMPLE
    glyphs[names[ord(c)]] = glyph
font.setupGlyf(glyphs)
font.setupHorizontalMetrics({k: (2600, getattr(g, "xMin", 0)) for k,g in glyphs.items()})
font.setupHorizontalHeader(ascent=1900, descent=-500)
font.setupNameTable(dict(familyName="Pult Symbols", styleName="Regular",
                         fullName="Pult Symbols", psName="PultSymbols"))
font.setupOS2(sTypoAscender=1900, sTypoDescender=-500, usWinAscent=1900, usWinDescent=500)
font.setupPost()
font.font["head"].created = font.font["head"].modified = 3800000000
font.save(Path(__file__).with_name("PultSymbols.ttf"))
