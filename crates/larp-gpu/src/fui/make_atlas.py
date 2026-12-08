"""Makes the interface's glyph atlas (atlas.r8: 1024 x H, one byte a texel) and its metrics (metrics.rs), from
Fira Sans Condensed (SIL Open Font License 1.1, FONT-OFL.txt): face 0 SemiBold (menu text), face 1 ExtraBold
Italic (titles, numbers, drawn larger so big numbers stay sharp). Glyphs are drawn at EMS pixels with a PAD border; the shader shrinks them.
python3 make_atlas.py /usr/share/fonts/TTF"""
import sys, os
from PIL import Image, ImageDraw, ImageFont

root = sys.argv[1]
EMS, PAD, W = (56, 120), 3, 1024
faces = [ImageFont.truetype(os.path.join(root, f), em) for f, em in zip(("FiraSansCondensed-SemiBold.ttf", "FiraSansCondensed-ExtraBoldItalic.ttf"), EMS)]
chars = [chr(c) for c in range(32, 127)]
cells, x, y, row = [], 0, 0, 0
glyphs = []
for fi, f in enumerate(faces):
    asc, desc = f.getmetrics()
    for ch in chars:
        b = f.getbbox(ch)  # relative to the origin at the ascent line's top
        adv = f.getlength(ch)
        w, h = (b[2] - b[0] + 2 * PAD, b[3] - b[1] + 2 * PAD) if ch != " " else (0, 0)
        if x + w > W:
            x, y, row = 0, y + row, 0
        glyphs.append((fi, ch, x, y, w, h, b[0] - PAD, b[1] - PAD - asc, adv))
        x += w
        row = max(row, h)
H = y + row
img = Image.new("L", (W, H), 0)
d = ImageDraw.Draw(img)
for fi, ch, x, y, w, h, ox, oy, adv in glyphs:
    if w:
        asc = faces[fi].getmetrics()[0]
        d.text((x - ox, y - oy - asc), ch, font=faces[fi], fill=255)
here = os.path.dirname(os.path.abspath(__file__))
open(os.path.join(here, "atlas.r8"), "wb").write(img.tobytes())
img.save(os.path.join(here, "atlas_preview.png"))
with open(os.path.join(here, "metrics.rs"), "w") as m:
    m.write("// Made by make_atlas.py: the atlas's size, the em the glyphs were drawn at, and each face's glyphs\n")
    m.write("// from ' ' to '~': (x, y, w, h) in the atlas, (left, top) from the pen at the baseline, advance; in atlas pixels.\n")
    m.write(f"pub(super) const ATLAS_W: u32 = {W};\npub(super) const ATLAS_H: u32 = {H};\npub(super) const EM: [f32; 2] = [{EMS[0]}.0, {EMS[1]}.0];\n")
    m.write("pub(super) const GLYPHS: [[([u16; 4], [i16; 2], f32); 95]; 2] = [\n")
    for fi in range(len(faces)):
        m.write("    [\n")
        for g in glyphs[fi * 95:(fi + 1) * 95]:
            _, ch, x, y, w, h, ox, oy, adv = g
            m.write(f"        ([{x}, {y}, {w}, {h}], [{ox}, {oy}], {adv:.2f}),\n")
        m.write("    ],\n")
    m.write("];\n")
print(W, H)
