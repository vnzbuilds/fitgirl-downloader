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

def tile(border):
    b = f'<rect x="{32+border/2}" y="{32+border/2}" width="{960-border}" height="{960-border}" rx="{224-border/2}" fill="none" stroke="{EDGE}" stroke-width="{border}"/>' if border else ""
    return f'<rect x="32" y="32" width="960" height="960" rx="224" fill="{PANEL}"/>{b}'

def svg(kind):
    """kind 'full' (>=48 px) or 'small' (<=32 px, fewer, bolder parts)."""
    if kind == "full":
        body = f'''
  <rect x="420" y="150" width="184" height="176" rx="40" fill="{BLUE}"/>
  <rect x="420" y="364" width="184" height="98" rx="40" fill="{BLUE}"/>
  <path d="M250 508H774L512 756Z" fill="{BLUE}" stroke="{BLUE}" stroke-width="64" stroke-linejoin="round"/>
  <rect x="150" y="820" width="228" height="82" rx="34" fill="{GREEN}"/>
  <rect x="398" y="820" width="228" height="82" rx="34" fill="{GREEN}"/>
  <rect x="646" y="820" width="228" height="82" rx="34" fill="{GREEN}"/>'''
        t = tile(16)
    else:
        body = f'''
  <rect x="404" y="124" width="216" height="250" rx="44" fill="{BLUE}"/>
  <path d="M222 452H802L512 740Z" fill="{BLUE}" stroke="{BLUE}" stroke-width="84" stroke-linejoin="round"/>
  <rect x="112" y="822" width="252" height="108" rx="38" fill="{GREEN}"/>
  <rect x="386" y="822" width="252" height="108" rx="38" fill="{GREEN}"/>
  <rect x="660" y="822" width="252" height="108" rx="38" fill="{GREEN}"/>'''
        t = tile(40)
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">{t}{body}\n</svg>\n'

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
