"""Regenerate every logo / icon file from the SVG source.

Concept: a download arrow whose shaft is chopped into segments, sitting on a
tray of three green segments -- the same "many connections, one file" chopped
bar the app uses for progress. Flat colours from the UI palette, no gloss.

Run:  python tools/make_logo.py
Needs Pillow and Chrome/Edge (headless) to rasterise the SVG.
"""
import os, shutil, subprocess, sys, tempfile
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"

BG, PANEL, EDGE = "#0f1115", "#16181e", "#323846"
BLUE, GREEN = "#4c8dff", "#3fb984"

DEFS = f'''<defs>
  <linearGradient id="t" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#20242e"/><stop offset="1" stop-color="#0f1115"/></linearGradient>
  <linearGradient id="r" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffffff" stop-opacity=".22"/><stop offset=".45" stop-color="#ffffff" stop-opacity=".04"/><stop offset="1" stop-color="#ffffff" stop-opacity=".08"/></linearGradient>
  <linearGradient id="b" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#6fa6ff"/><stop offset="1" stop-color="{BLUE}"/></linearGradient>
  <linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5bd1a0"/><stop offset="1" stop-color="{GREEN}"/></linearGradient>
</defs>'''

def svg(kind):
    """The mark is an "F" (FitGirl) whose stem is a download arrow and whose
    arms are chopped segments (the multi-connection progress bar)."""
    if kind == "full":
        rim, o = 14, 0
        parts = [
            ("b", 300, 168, 172, 262),            # shaft upper
            ("b", 300, 462, 172, 150),            # shaft lower (chopped)
            ("b", 484, 168, 220, 112),            # top arm seg 1
            ("b", 716, 168, 84, 112),             # top arm seg 2
            ("g", 484, 372, 160, 96),             # mid arm seg 1
            ("g", 656, 372, 84, 96),              # mid arm seg 2
        ]
        head = f'<path d="M206 650H566L386 826Z" fill="url(#b)" stroke="url(#b)" stroke-width="64" stroke-linejoin="round"/>'
        rad = 40
    else:
        rim, o = 36, 0
        parts = [
            ("b", 280, 150, 210, 560),
            ("b", 514, 150, 330, 150),
            ("g", 514, 346, 250, 126),
        ]
        head = f'<path d="M200 690H570L385 826Z" fill="url(#b)" stroke="url(#b)" stroke-width="84" stroke-linejoin="round"/>'
        rad = 44
    rects = "".join(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{rad if h>90 else 34}" fill="url(#{c})"/>' for c, x, y, w, h in parts)
    # pre-shift so the F + arrow block sits centred in the tile
    inner = f'<g transform="translate(17 -2)">{rects}{head}</g>'
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">{DEFS}'
            f'<rect x="32" y="32" width="960" height="960" rx="224" fill="url(#t)"/>'
            f'<rect x="{32+rim/2}" y="{32+rim/2}" width="{960-rim}" height="{960-rim}" rx="{224-rim/2}" fill="none" stroke="url(#r)" stroke-width="{rim}"/>'
            f'{inner}</svg>')

def chrome():
    for p in (r"C:\Program Files\Google\Chrome\Application\chrome.exe",
              r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
              r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"):
        if os.path.exists(p):
            return p
    sys.exit("Chrome/Edge not found")

def raster(svg_text, size=1024):
    with tempfile.TemporaryDirectory() as d:
        s, out = Path(d, "l.svg"), Path(d, "l.png")
        s.write_text(svg_text, encoding="utf-8")
        html = Path(d, "l.html")
        html.write_text(f'<html><body style="margin:0;background:transparent"><img src="l.svg" width="{size}" height="{size}" style="display:block"></body></html>')
        subprocess.run([chrome(), "--headless=new", "--disable-gpu", "--hide-scrollbars",
                        "--default-background-color=00000000", f"--window-size={size},{size}",
                        f"--screenshot={out}", html.as_uri()], check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return Image.open(out).convert("RGBA").copy()

def main():
    ASSETS.mkdir(exist_ok=True)
    (ASSETS / "logo.svg").write_text(svg("full"), encoding="utf-8")
    full = raster(svg("full"))
    small = raster(svg("small"))
    full.save(ASSETS / "logo.png")
    def at(n):
        src = full if n >= 48 else small
        return src.resize((n, n), Image.LANCZOS)
    for n in (256, 96, 64, 48, 40, 32):
        at(n).save(ASSETS / f"logo_{n}.png")
    frames = {n: at(n) for n in (256, 128, 64, 48, 32, 24, 16)}
    frames[256].save(ASSETS / "icon.ico", sizes=[(n, n) for n in frames],
                     append_images=[frames[n] for n in frames if n != 256])
    (ROOT / "src-tauri" / "icons").mkdir(parents=True, exist_ok=True)
    (ROOT / "ui").mkdir(exist_ok=True)
    shutil.copy(ASSETS / "icon.ico", ROOT / "src-tauri" / "icons" / "icon.ico")
    shutil.copy(ASSETS / "logo_256.png", ROOT / "src-tauri" / "icons" / "icon.png")
    shutil.copy(ASSETS / "logo_96.png", ROOT / "ui" / "logo.png")
    # contact sheet for eyeballing (not committed)
    sheet = Image.new("RGBA", (1100, 700), BG)
    light = Image.new("RGBA", (1100, 350), "#f2f3f5"); sheet.paste(light, (0, 350))
    for row, y in ((0, 20), (1, 370)):
        x = 20
        for n in (16, 32, 64, 256):
            im = at(n); sheet.alpha_composite(im, (x, y)); x += n + 40
    sheet.alpha_composite(full.resize((320, 320), Image.LANCZOS), (760, 20))
    sheet.save(os.environ.get("LOGO_SHEET", str(ROOT / "assets" / ".sheet.png")))

if __name__ == "__main__":
    main()
