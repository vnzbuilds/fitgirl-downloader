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

GLYPH = "M53.572,0.033c2.788-0.219,5.186,0.668,6.766,1.836 c1.657,1.227,2.976,2.67,3.866,4.736c0.839,1.947,0.773,4.977,0.773,7.83c0.001,14.092-0.171,28.816-0.097,42.578 c0.015,2.748,0.161,5.812-0.628,7.779c-0.803,2-2.04,3.568-3.674,4.93c-1.569,1.309-3.514,2.168-6.379,2.225 c-2.645,0.051-5.578-0.098-8.409-0.098c-5.534,0-11.183-0.049-16.964-0.049c-2.794,0.002-5.607,0.043-8.409,0 c-2.818-0.041-5.668,0.08-8.458-0.096c-5.189-0.328-8.641-3.129-10.535-6.67c-1.002-1.871-1.647-4.512-1.354-7.152 c0.289-2.59,1.119-4.43,2.368-6.234c3.498-5.053,7.165-10.037,10.729-15.078c0.596-0.844,1.138-1.719,1.739-2.562 c1.779-2.492,3.454-5.041,5.365-7.49c1.225-1.572,2.715-3.031,4.784-3.818c5.195-1.975,9.759,0.504,11.985,3.77 c1.264,1.853,1.999,4.002,1.74,6.766c-0.237,2.529-1.271,4.299-2.514,6.09c-2.018,2.91-4.084,5.865-6.089,8.941 c-0.267,0.408-0.64,0.938-0.58,1.547c0.198,2.023,4.381,1.4,6.621,1.4c1.85,0,3.655,0.291,5.316,0 c1.211-0.213,2.356-1.416,2.609-2.658c0.205-1.004,0.049-2.277,0.049-3.527c-0.002-7.246,0.097-14.104,0.096-21.459 c0-3.518,0.001-7.217,0-10.777c0-2.465,0.095-4.588,0.87-6.428c0.722-1.711,1.816-3.047,3.191-4.156 C49.712,1.11,51.298,0.211,53.572,0.033z"   # supplied glyph, viewBox 0 0 64.979 71.958

DEFS = f'''<defs>
  <linearGradient id="t" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5f9bff"/><stop offset="1" stop-color="#2f6be0"/></linearGradient>
</defs>'''

def svg(kind):
    """Supplied rounded glyph in white on a blue tile (flat, no gloss).
    'small' (<=32 px) is the same glyph, just scaled up."""
    h = 600 if kind == "full" else 690
    k = h / 71.958
    tx, ty = 512 - 64.979 * k / 2, 512 - h / 2
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">{DEFS}'
            f'<rect x="32" y="32" width="960" height="960" rx="224" fill="url(#t)"/>'
            f'<path transform="translate({tx:.1f} {ty:.1f}) scale({k:.4f})" fill="#fff" fill-rule="evenodd" d="{GLYPH}"/></svg>')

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
