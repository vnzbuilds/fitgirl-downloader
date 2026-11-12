# FitGirl Downloader

Paste a FitGirl Repacks page link, or a list of hoster links, and press **Download**. The app finds the parts, downloads them with its own multi-connection engine and unpacks them when the last one lands. No IDM, no browser, no import step.

Built with Rust, Tauri and an HTML interface: one small executable, crisp at any display scale.

## Features

- **Segmented downloader** - several connections per file and several files at once; an idle connection takes over half of the largest unfinished range, so one slow connection never holds a part back
- **IDM-style connection view** - a bar cut at every connection's start position, a live connection table, a bar per file and an overall bar
- **Resume** - progress is saved next to each part (`.part` + `.part.json`); stop, close the app or lose the connection and it carries on where it left off
- **Real files only** - every part's first bytes are checked, so an ads page or HTML error is rejected instead of being saved as a broken `.rar`
- **Expired links refresh themselves** - a fresh link is requested and the transfer continues
- **Auto-extract** - unpacks all archive sets with the bundled 7-Zip, optionally deleting the archives afterwards
- **System tray** - closing the window while a download or extraction runs hides it to the tray and keeps going; hover the icon for progress, click it to reopen, Quit from its menu to stop
- **Several links at once** - the link box grows to show every pasted link
- **New download, Cancel and delete** - clear the window for the next game, or stop and remove the game folder the app created

## Mirrors

| Mirror | Status |
| --- | --- |
| FileKeeper | Supported, used by default. Ranges and 16 parallel connections work. |
| Pixeldrain, direct file links | Supported |
| FuckingFast | Tried last. Usually sits behind a Cloudflare browser check, which the app does not get around; it reports this and you pick another mirror. |
| DataNodes and others | Not offered. They need a browser (ad-gated countdown tokens or captcha). |

## Install

Run `installer\FitGirlDownloader-Setup-<version>.exe`. It installs per user (no admin prompt) and adds a Start Menu entry and an uninstaller. It needs the Microsoft Edge WebView2 runtime, which ships with Windows 11 and current Windows 10.

The installer is not code-signed, so the first run shows a SmartScreen prompt: **More info**, then **Run anyway**.

## Usage

1. Copy the game page link from fitgirl-repacks.site and paste it into the link box (several links, one per line, also work).
2. Check **Save to** in the sidebar. A folder named after the game is created inside it.
3. Press **Download**. **Stop** pauses; **Download** again resumes, and retries only the parts that failed.

Settings holds the mirror, connections per file (default 8), files at once (default 2), extract when finished and delete archives after extracting. Drag the bar above the Overview panel to resize it.

## Build from source

Needs [Rust](https://rustup.rs), the Visual Studio C++ Build Tools, [7-Zip](https://www.7-zip.org/) and, for the installer, [Inno Setup 6](https://jrsoftware.org/isinfo.php).

```powershell
cargo test -p fgd-core          # engine, parser and extractor tests
cargo run -p fitgirl-downloader # run the app
.\build_exe.bat                 # release build, bundles 7-Zip, builds the installer
```

## How it works

- `core/src/parser.rs` reads the page, groups links by mirror and turns a hoster page into the real file URL. For FileKeeper it follows the landing redirect, replays the page's own download form and takes the redirect to the file server.
- `core/src/downloader.rs` is the engine: range requests into a preallocated `.part` file, work stealing between connections, saved state for resume, retries and link refresh.
- `core/src/extractor.rs` groups the archives into sets and runs 7-Zip on each, reporting progress.
- `src-tauri/` is the app: window, commands and state. `ui/` is the interface.

## License

Personal project. Use and share freely. No warranty. 7-Zip is bundled under its own license (`7zip\License.txt`).
