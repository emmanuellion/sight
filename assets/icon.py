# Generates the app icons: `python assets/icon.py assets` (needs Pillow). Android draws the same bars in
# android/src/main/res/drawable/ic_launcher_fg.xml.
import sys
from PIL import Image, ImageDraw
BG, IDLE, VOICE = "#0F1316", "#56616B", "#4CD6A8"
# Same bars as android ic_launcher_fg.xml, in its 108-unit viewport: (x, top, bottom, color)
BARS = [(33, 48, 60, IDLE), (43, 40, 68, VOICE), (53, 32, 76, VOICE), (63, 42, 66, VOICE), (73, 50, 58, IDLE)]

def render(size, inset, radius, bars_span):
    S = 4 * size  # supersample for smooth edges
    im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    a, b = inset * S, S - inset * S
    d.rounded_rectangle([a, a, b, b], radius=radius * S, fill=BG)
    k = bars_span * S / 46  # bars are 46 units wide (33..79)
    ox, oy = S / 2 - 56 * k, S / 2 - 54 * k  # center of bars = (56, 54)
    for x, t, btm, c in BARS:
        d.rounded_rectangle([ox + x * k, oy + t * k, ox + (x + 6) * k, oy + btm * k], radius=3 * k, fill=c)
    return im.resize((size, size), Image.LANCZOS)

out = sys.argv[1]
# macOS: Big Sur grid, 824/1024 tile with 185 radius.
render(1024, 100 / 1024, 185 / 1024, 0.42).save(f"{out}/icon-mac.png")
# Windows: full-bleed tile, readable down to 16 px.
ico = render(256, 0.02, 0.22, 0.56)
ico.save(f"{out}/sight.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
