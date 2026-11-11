# FitGirl Downloader

Paste a FitGirl Repacks page link and press **Download**. The app finds the parts, downloads them with its own multi-connection engine and unpacks them when the last one lands. No IDM, no browser, no import step.

## Features

- **Built-in segmented downloader** - several connections per file and several files at once; an idle connection takes over half of the largest unfinished range, so one slow connection never holds a part back
- **IDM-style progress** - glossy green pipe bars: overall, one block per file, a strip cut at every connection's start position with a live connection table, and a bar in every file row
- **Resume** - progress is saved next to each part (`.part` + `.part.json`); stop, close the app or lose the connection and it carries on where it left off
- **Real files only** - every part's first bytes are checked, so an ads page or HTML error is rejected instead of being saved as a broken `.rar`
- **Expired links refresh themselves** - a fresh link is requested and the transfer continues
- **Auto-extract** - unpacks all archive sets with the bundled 7-Zip, optionally deleting the archives afterwards
- **Paste anything** - a repack page URL, or a list of hoster links copied from a paste

## Mirrors

| Mirror | Status |
| --- | --- |
| FileKeeper | Supported, used by default. Ranges and 16 parallel connections work. |
| Pixeldrain, direct file links | Supported |
| FuckingFast | Tried last. Usually sits behind a Cloudflare browser check, which the app does not get around; it reports this and you pick another mirror. |
| DataNodes and others | Not offered. They need a browser (ad-gated countdown tokens or captcha). |

## Install

```powershell
.\build_exe.bat
```

This produces `installer\FitGirlDownloader-Setup-3.0.0.exe`. It installs per user (no admin prompt) and adds a Start Menu entry and an uninstaller. The portable app folder is left in `dist\FitGirlDownloader\`.

The build copies `7z.exe` and `7z.dll` from the 7-Zip installed on the build machine into the app, so the installed app needs nothing else. Building needs Python 3.10+, [7-Zip](https://www.7-zip.org/) and [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`).

The installer is not code-signed, so the first run shows a SmartScreen prompt: **More info**, then **Run anyway**.

## Usage

1. Copy the game page link from fitgirl-repacks.site and paste it into **Link**.
2. Check **Save to**. A folder named after the game is created inside it.
3. Press **Download**. **Stop** pauses; **Download** again resumes, and retries only the parts that failed.

Options: mirror, connections per file (default 8), files at once (default 2), extract when finished, delete archives after extracting. **Extract now** unpacks a folder you downloaded earlier.

## Run from source

```powershell
pip install -r requirements.txt
python gui.py
python -m unittest discover tests
```

## How it works

- `fitgirl_parser.py` reads the page, groups links by mirror and turns a hoster page into the real file URL. For FileKeeper it replays the page's own download form and takes the redirect to the file server.
- `downloader.py` is the engine: range requests into a preallocated `.part` file, work stealing between connections, saved state for resume, retries and link refresh.
- `extractor.py` groups the archives into sets and runs 7-Zip on each, reporting progress.
- `gui.py` is the Tkinter window.

## License

Personal project. Use and share freely. No warranty. 7-Zip is bundled under its own license (`7zip\License.txt`).
