"""
Renders the HD logo: assets/logo.png (1024), logo_256/96/64/48/40/32.png and icon.ico (16-256).
Run: python tools/make_logo.py

Glossy emerald tile with a 3D pipe-style download arrow, drawn at 2048 px and downsampled.
"""
import os
from PIL import Image, ImageChops, ImageDraw, ImageFilter

S = 2048
OUT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "assets")
os.makedirs(OUT, exist_ok=True)

TILE = [(0.0, (124, 244, 188)), (0.5, (46, 196, 134)), (1.0, (18, 128, 90))]
PIPE_H = [(0.0, (3, 36, 25)), (0.34, (16, 110, 74)), (0.55, (8, 66, 45)), (1.0, (2, 24, 17))]   # lit from the left
PIPE_V = [(0.0, (16, 110, 74)), (0.35, (8, 70, 48)), (1.0, (2, 24, 17))]                          # lit from the top


def lerp(stops, t):
    for (t0, c0), (t1, c1) in zip(stops, stops[1:]):
        if t <= t1:
            k = (t - t0) / (t1 - t0) if t1 > t0 else 0
            return tuple(int(c0[i] + (c1[i] - c0[i]) * k) for i in range(3))
    return stops[-1][1]


def gradient(size, stops, vertical=True):
    w, h = size
    ramp = Image.new("RGB", (1, h) if vertical else (w, 1))
    n = h if vertical else w
    for i in range(n):
        ramp.putpixel((0, i) if vertical else (i, 0), lerp(stops, i / max(1, n - 1)))
    return ramp.resize(size)


def mask_of(draw_fn):
    m = Image.new("L", (S, S), 0)
    draw_fn(ImageDraw.Draw(m))
    return m


tile_mask = mask_of(lambda d: d.rounded_rectangle((16, 16, S - 17, S - 17), radius=int(S * 0.225), fill=255))
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
img.paste(gradient((S, S), TILE), (0, 0), tile_mask)

# Glass highlight across the upper half, fading out
gloss = Image.new("RGBA", (S, S), (255, 255, 255, 0))
gd = ImageDraw.Draw(gloss)
for y in range(0, int(S * 0.5)):
    gd.line((0, y, S, y), fill=(255, 255, 255, int(120 * (1 - y / (S * 0.5)) ** 1.6)))
curve = mask_of(lambda d: d.ellipse((-S * 0.35, -S * 1.15, S * 1.35, S * 0.52), fill=255))
gloss.putalpha(ImageChops.multiply(gloss.getchannel("A"), ImageChops.multiply(curve, tile_mask)))
img = Image.alpha_composite(img, gloss)

# Thin inner rim
rim = Image.new("RGBA", (S, S), (0, 0, 0, 0))
ImageDraw.Draw(rim).rounded_rectangle((16, 16, S - 17, S - 17), radius=int(S * 0.225), outline=(6, 70, 48, 150), width=10)
img = Image.alpha_composite(img, rim)

cx = S // 2
shaft = mask_of(lambda d: d.rounded_rectangle((cx - 120, 430, cx + 120, 1010), radius=120, fill=255))
head = mask_of(lambda d: d.polygon([(cx - 400, 900), (cx + 400, 900), (cx, 1370)], fill=255)).filter(ImageFilter.GaussianBlur(1.5))
tray = mask_of(lambda d: (d.line([(470, 1450), (470, 1640), (S - 470, 1640), (S - 470, 1450)], fill=255, width=150, joint="curve"),
                          [d.ellipse((x - 75, y - 75, x + 75, y + 75), fill=255) for x, y in
                           ((470, 1450), (S - 470, 1450), (470, 1640), (S - 470, 1640))]))

# Soft drop shadow under the glyph
glyph = ImageChops.lighter(ImageChops.lighter(shaft, head), tray)
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
shadow.putalpha(glyph.filter(ImageFilter.GaussianBlur(26)).point(lambda v: int(v * 0.38)))
shadow = ImageChops.offset(shadow, 0, 34)
img = Image.alpha_composite(img, shadow)

ARROW = [(0.0, (3, 36, 25)), (0.30, (14, 100, 68)), (0.46, (22, 128, 88)), (0.62, (10, 78, 54)), (1.0, (2, 24, 17))]
for mask, ramp, vertical, box in ((ImageChops.lighter(shaft, head), ARROW, False, (cx - 400, 430, cx + 400, 1370)),
                                  (tray, PIPE_V, True, (395, 1375, S - 395, 1715))):
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    fill = Image.new("RGB", (S, S), ramp[-1][1])
    fill.paste(gradient((box[2] - box[0], box[3] - box[1]), ramp, vertical), (box[0], box[1]))
    layer.paste(fill, (0, 0), mask)
    img = Image.alpha_composite(img, layer)

# Specular streak down the shaft and along the tray
spec = Image.new("RGBA", (S, S), (0, 0, 0, 0))
sd = ImageDraw.Draw(spec)
sd.rounded_rectangle((cx - 78, 470, cx - 46, 960), radius=16, fill=(190, 255, 225, 150))
sd.rounded_rectangle((540, 1458, S - 540, 1484), radius=13, fill=(190, 255, 225, 100))
img = Image.alpha_composite(img, spec)

master = img.resize((1024, 1024), Image.LANCZOS)
master.save(os.path.join(OUT, "logo.png"))
for size in (256, 96, 64, 48, 40, 32):
    master.resize((size, size), Image.LANCZOS).save(os.path.join(OUT, f"logo_{size}.png"))
frames = [img.resize((n, n), Image.LANCZOS) for n in (256, 128, 64, 48, 32, 24, 16)]
frames[0].save(os.path.join(OUT, "icon.ico"), sizes=[(n, n) for n in (256, 128, 64, 48, 32, 24, 16)],
               append_images=frames[1:])
print("wrote", OUT)
