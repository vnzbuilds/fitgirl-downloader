import json
import os
import re
import sys
import time
import threading
import tkinter as tk
import tkinter.font as tkfont
from tkinter import ttk, messagebox, filedialog

from fitgirl_parser import FitGirlParser, DOWNLOADABLE_HOSTS
from downloader import DownloadEngine, DONE, FAILED, DOWNLOADING, RESOLVING
from extractor import ArchiveExtractor

# If running as a frozen PyInstaller executable, set working dir to the exe location
if getattr(sys, 'frozen', False):
    os.chdir(os.path.dirname(sys.executable))

# Ensure UTF-8 output on Windows
if sys.platform == "win32":
    try:
        if sys.stdout is not None:
            sys.stdout.reconfigure(encoding='utf-8')
        if sys.stderr is not None:
            sys.stderr.reconfigure(encoding='utf-8')
    except (AttributeError, Exception):
        pass

APP_NAME = "FitGirl Downloader"
TICK_MS = 500
AUTO = "Auto (best available)"
SETTINGS_PATH = os.path.join(os.environ.get('APPDATA') or os.path.expanduser('~'), 'FitGirlDownloader', 'settings.json')


def default_download_dir():
    for candidate in (r"D:\Downloads", os.path.join(os.path.expanduser('~'), 'Downloads')):
        if os.path.isdir(candidate):
            return candidate
    return os.path.expanduser('~')


def load_settings():
    try:
        with open(SETTINGS_PATH, 'r', encoding='utf-8') as f:
            data = json.load(f)
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def save_settings(data):
    try:
        os.makedirs(os.path.dirname(SETTINGS_PATH), exist_ok=True)
        with open(SETTINGS_PATH, 'w', encoding='utf-8') as f:
            json.dump(data, f, indent=2)
    except OSError:
        pass


def resource_path(rel):
    """Resolve a bundled asset both from source and from a PyInstaller exe."""
    base = getattr(sys, '_MEIPASS', os.path.dirname(os.path.abspath(__file__)))
    return os.path.join(base, rel)


def format_bytes(num_bytes):
    if num_bytes < 1024:
        return f"{num_bytes} B"
    elif num_bytes < 1024 ** 2:
        return f"{num_bytes / 1024:.1f} KB"
    elif num_bytes < 1024 ** 3:
        return f"{num_bytes / (1024 ** 2):.1f} MB"
    else:
        return f"{num_bytes / (1024 ** 3):.2f} GB"


def format_time(seconds):
    if seconds <= 0 or seconds > 3600 * 24 * 7:
        return "--:--"
    m, s = divmod(int(seconds), 60)
    h, m = divmod(m, 60)
    if h > 0:
        return f"{h}h {m:02d}m {s:02d}s"
    return f"{m:02d}m {s:02d}s"


def safe_name(name):
    """Strip characters Windows refuses in file and folder names."""
    return re.sub(r'[<>:"/\\|?*]', '', name).strip().rstrip('.') or 'fitgirl_downloads'


class Palette:
    """One graphite base, one emerald accent. Amber and red are reserved for real warnings and errors."""
    BG = "#0b0d10"
    RAISED = "#14181e"      # hover wash and zebra rows
    LINE = "#222730"        # hairlines and idle underlines
    LINE_STRONG = "#343a45"
    TEXT = "#e8eaed"
    MUTED = "#8a919c"
    FAINT = "#5c636e"       # disabled only
    ACCENT = "#3ddc97"
    ACCENT_HOVER = "#62e8ae"
    ACCENT_PRESS = "#2fb97d"
    ACCENT_DIM = "#17493a"
    ON_ACCENT = "#06231a"
    AMBER = "#e0a43a"
    RED = "#ef6b63"
    RED_DARK = "#8f2f2a"
    RED_PRESS = "#702420"


P = Palette
UI_FONT = "Segoe UI"
MONO_FONT = "Consolas"
SCALE = 1.0


def px(n):
    """Pixel sizes follow the display scale; point sizes already do."""
    return max(1, int(round(n * SCALE)))


def _pick_fonts(root):
    global UI_FONT, MONO_FONT
    have = set(tkfont.families(root))
    UI_FONT = "Segoe UI Variable Text" if "Segoe UI Variable Text" in have else "Segoe UI"
    MONO_FONT = "Cascadia Mono" if "Cascadia Mono" in have else "Consolas"


# ------------------------------------------------------------------ widgets
class FlatButton(tk.Label):
    """Flat rectangular button. Primary is solid; secondary is outlined; ghost is text only."""
    VARIANTS = {
        'primary': dict(bg=P.ACCENT, hover=P.ACCENT_HOVER, press=P.ACCENT_PRESS, fg=P.ON_ACCENT,
                        fg_hover=P.ON_ACCENT, border=P.ACCENT),
        'secondary': dict(bg=P.BG, hover=P.RAISED, press=P.LINE, fg=P.TEXT,
                          fg_hover=P.TEXT, border=P.LINE_STRONG),
        'ghost': dict(bg=P.BG, hover=P.RAISED, press=P.LINE, fg=P.MUTED,
                      fg_hover=P.TEXT, border=P.BG),
        'danger': dict(bg=P.BG, hover=P.RED_DARK, press=P.RED_PRESS, fg=P.RED,
                       fg_hover="#ffffff", border=P.RED_DARK),
    }

    def __init__(self, parent, text, command=None, variant='secondary', padx=18, pady=8):
        self._cmd, self._variant = command, variant
        self._state, self._hover, self._down = 'normal', False, False
        super().__init__(parent, text=text, font=(UI_FONT, 9, 'bold'), padx=px(padx), pady=px(pady),
                         bd=0, highlightthickness=px(1), takefocus=1, cursor='hand2')
        self.bind('<Enter>', lambda e: self._set(hover=True))
        self.bind('<Leave>', lambda e: self._set(hover=False, down=False))
        self.bind('<ButtonPress-1>', lambda e: (self.focus_set(), self._set(down=True)))
        self.bind('<ButtonRelease-1>', self._release)
        self.bind('<space>', lambda e: self._invoke())
        self.bind('<Return>', lambda e: self._invoke())
        self._render()

    def _set(self, **kw):
        for k, v in kw.items():
            setattr(self, '_' + k, v)
        self._render()

    def _release(self, e):
        was_down = self._down
        self._set(down=False)
        if was_down and 0 <= e.x < self.winfo_width() and 0 <= e.y < self.winfo_height():
            self._invoke()

    def _invoke(self):
        if self._state == 'normal' and self._cmd:
            self._cmd()

    def _render(self):
        v = self.VARIANTS[self._variant]
        if self._state == 'disabled':
            bg, fg, border, cursor = P.BG, P.FAINT, P.LINE, 'arrow'
        else:
            bg = v['press'] if self._down else v['hover'] if self._hover else v['bg']
            fg = v['fg_hover'] if self._hover else v['fg']
            border, cursor = v['border'], 'hand2'
        tk.Label.configure(self, bg=bg, fg=fg, highlightbackground=border,
                           highlightcolor=P.TEXT, cursor=cursor)

    def configure(self, cnf=None, **kw):
        if isinstance(cnf, dict):
            kw = {**cnf, **kw}
        for key in ('variant', 'state', 'command'):
            if key in kw:
                attr = {'variant': '_variant', 'state': '_state', 'command': '_cmd'}[key]
                setattr(self, attr, kw.pop(key))
        if kw:
            tk.Label.configure(self, **kw)
        self._render()

    config = configure


class Underlined(tk.Frame):
    """Holds one control and draws a 2px underline beneath it. The underline carries focus state."""

    def __init__(self, parent):
        super().__init__(parent, bg=P.BG)
        self.body = tk.Frame(self, bg=P.BG)
        self.body.pack(fill='x')
        self.line = tk.Frame(self, bg=P.LINE, height=px(2))
        self.line.pack(fill='x')
        self._focused = False

    def track(self, widget):
        def focus(on):
            self._focused = on
            self.line.configure(bg=P.ACCENT if on else P.LINE)
        widget.bind('<FocusIn>', lambda e: focus(True), add='+')
        widget.bind('<FocusOut>', lambda e: focus(False), add='+')
        widget.bind('<Enter>', lambda e: None if self._focused else self.line.configure(bg=P.LINE_STRONG), add='+')
        widget.bind('<Leave>', lambda e: None if self._focused else self.line.configure(bg=P.LINE), add='+')


class Field(Underlined):
    def __init__(self, parent, textvariable=None, width=None, font=None):
        super().__init__(parent)
        self.entry = tk.Entry(self.body, textvariable=textvariable, bd=0, relief='flat', bg=P.BG,
                              fg=P.TEXT, insertbackground=P.TEXT, disabledforeground=P.MUTED,
                              selectbackground=P.ACCENT_DIM, selectforeground=P.TEXT,
                              highlightthickness=0, font=font or (UI_FONT, 10), width=width or 20)
        self.entry.pack(fill='x', ipady=px(5))
        self.track(self.entry)


class ProgressLine(tk.Canvas):
    """4px line with an eased fill. Two rectangles, moved with coords(), never redrawn."""

    def __init__(self, parent, height=4):
        self._h = px(height)
        super().__init__(parent, height=self._h, bg=P.BG, highlightthickness=0, bd=0)
        self._track = self.create_rectangle(0, 0, 0, self._h, fill=P.LINE, width=0)
        self._fill = self.create_rectangle(0, 0, 0, self._h, fill=P.ACCENT, width=0)
        self._target = self._shown = 0.0
        self._job = None
        self.bind('<Configure>', lambda e: self._layout())

    def _layout(self):
        w = self.winfo_width()
        self.coords(self._track, 0, 0, w, self._h)
        self.coords(self._fill, 0, 0, w * self._shown / 100, self._h)

    def set(self, value):
        self._target = max(0.0, min(100.0, float(value)))
        if self._target < self._shown:      # jumps backwards (a new phase) snap instead of sliding
            self._shown = self._target
            self._layout()
            return
        if self._job is None:
            self._step()

    def _step(self):
        self._job = None
        diff = self._target - self._shown
        self._shown = self._target if abs(diff) < 0.2 else self._shown + diff * 0.25
        self._layout()
        if self._shown != self._target:
            self._job = self.after(16, self._step)


# ---------------------------------------------------------------------- app
# ---------------------------------------------------------------------- app
class DownloaderApp:
    """One window, one flow: paste a link, press Download. The app fetches the parts with its own
    multi-connection engine and unpacks them when the last one lands."""

    def __init__(self, root):
        global SCALE
        self.root = root
        SCALE = max(1.0, root.winfo_fpixels('1i') / 96.0)
        _pick_fonts(root)

        self.root.title(APP_NAME)
        sh = self.root.winfo_screenheight()
        self.root.geometry(f"{px(900)}x{min(px(780), sh - 90)}")
        self.root.minsize(px(760), px(620))
        self.root.configure(bg=P.BG)
        self._load_logo()

        self.style = ttk.Style()
        if 'clam' in self.style.theme_names():
            self.style.theme_use('clam')
        self._configure_styles()

        self.settings = load_settings()
        self.parser = FitGirlParser()
        self.extractor = ArchiveExtractor()

        self.parsed = None          # result of the last analysed paste
        self.parsed_text = None     # the text it was analysed from
        self.engine = None
        self.folder = None          # folder of the current / last download
        self.state = 'idle'         # idle | analysing | downloading | extracting
        self._rows = {}             # tree row cache, so only changed rows are redrawn
        self._speed = 0.0
        self._last_bytes = 0
        self._last_tick = 0.0
        self._started = 0.0

        self._build()
        self.root.protocol('WM_DELETE_WINDOW', self._on_close)
        self.link_text.focus_set()
        if not self.extractor.tool_path:
            self.log("7-Zip was not found, so automatic extraction is off. Install 7-Zip to enable it.", 'warn')

    def _load_logo(self):
        self.logo_small = None
        try:
            icon = tk.PhotoImage(file=resource_path(os.path.join("assets", "logo.png")))
            self.root.iconphoto(True, icon)
            factor = max(1, icon.width() // px(30))
            self.logo_small = icon.subsample(factor, factor)
            self._logo_ref = icon
        except Exception:
            pass
        try:
            self.root.iconbitmap(resource_path(os.path.join("assets", "icon.ico")))
        except Exception:
            pass

    # ------------------------------------------------------------------ styling
    def _configure_styles(self):
        """ttk is only used for Treeview, Combobox and Scrollbar; everything else is plain Tk."""
        s = self.style
        self.root.option_add('*Font', (UI_FONT, 10))
        self.root.option_add('*TCombobox*Listbox.background', P.RAISED)
        self.root.option_add('*TCombobox*Listbox.foreground', P.TEXT)
        self.root.option_add('*TCombobox*Listbox.selectBackground', P.ACCENT_DIM)
        self.root.option_add('*TCombobox*Listbox.selectForeground', P.TEXT)
        self.root.option_add('*TCombobox*Listbox.font', (UI_FONT, 10))

        s.configure('.', background=P.BG, foreground=P.TEXT, fieldbackground=P.BG,
                    bordercolor=P.BG, lightcolor=P.BG, darkcolor=P.BG,
                    troughcolor=P.BG, focuscolor=P.BG, font=(UI_FONT, 10))
        s.configure('TCombobox', fieldbackground=P.BG, background=P.BG, foreground=P.TEXT,
                    arrowcolor=P.MUTED, padding=[0, 5], bordercolor=P.BG, lightcolor=P.BG,
                    darkcolor=P.BG, borderwidth=0)
        s.map('TCombobox', fieldbackground=[('readonly', P.BG)], foreground=[('readonly', P.TEXT)],
              background=[('active', P.BG)], arrowcolor=[('active', P.TEXT)])

        s.layout('Treeview', [('Treeview.treearea', {'sticky': 'nswe'})])
        s.configure('Treeview', background=P.BG, fieldbackground=P.BG, foreground=P.TEXT,
                    rowheight=px(28), borderwidth=0, font=(UI_FONT, 9))
        s.configure('Treeview.Heading', background=P.BG, foreground=P.MUTED,
                    font=(UI_FONT, 9), padding=[px(8), px(8)], relief='flat', borderwidth=0)
        s.map('Treeview', background=[('selected', P.ACCENT_DIM)], foreground=[('selected', P.TEXT)])
        s.map('Treeview.Heading', background=[('active', P.BG)], foreground=[('active', P.TEXT)])

        s.layout('Vertical.TScrollbar', [('Vertical.Scrollbar.trough', {
            'children': [('Vertical.Scrollbar.thumb', {'expand': '1', 'sticky': 'nswe'})],
            'sticky': 'ns'})])
        s.configure('Vertical.TScrollbar', background=P.LINE, troughcolor=P.BG, bordercolor=P.BG,
                    lightcolor=P.LINE, darkcolor=P.LINE, width=px(8), gripcount=0)
        s.map('Vertical.TScrollbar', background=[('active', P.MUTED)])

    # ------------------------------------------------------------------- layout
    def _rule(self, parent, pady=(0, 0)):
        tk.Frame(parent, bg=P.LINE, height=1).pack(fill='x', pady=pady)

    def _form_row(self, form, label):
        r = form.grid_size()[1]
        tk.Label(form, text=label, font=(UI_FONT, 10), bg=P.BG, fg=P.MUTED,
                 anchor='w').grid(row=r, column=0, sticky='nw', pady=px(8))
        cell = tk.Frame(form, bg=P.BG)
        cell.grid(row=r, column=1, sticky='ew', pady=px(6))
        return cell

    def _combo(self, parent, values, value, width):
        wrap = Underlined(parent)
        combo = ttk.Combobox(wrap.body, state='readonly', width=width, values=values)
        combo.set(value)
        combo.pack(fill='x')
        wrap.track(combo)
        return wrap, combo

    def _check(self, parent, text, var):
        return tk.Checkbutton(parent, text=text, variable=var, bg=P.BG, fg=P.TEXT, selectcolor=P.BG,
                              activebackground=P.BG, activeforeground=P.TEXT, bd=0, highlightthickness=0,
                              font=(UI_FONT, 10), anchor='w', cursor='hand2')

    def _stat(self, parent, label, initial):
        col = tk.Frame(parent, bg=P.BG)
        col.pack(side='left', padx=(px(26), 0))
        tk.Label(col, text=label, font=(UI_FONT, 9), bg=P.BG, fg=P.MUTED).pack(anchor='w')
        val = tk.Label(col, text=initial, font=(MONO_FONT, 11, 'bold'), bg=P.BG, fg=P.TEXT)
        val.pack(anchor='w')
        return val

    def _build(self):
        page = tk.Frame(self.root, bg=P.BG)
        page.pack(fill='both', expand=True, padx=px(34), pady=(px(22), px(16)))

        brand = tk.Frame(page, bg=P.BG)
        brand.pack(fill='x', pady=(0, px(16)))
        if self.logo_small is not None:
            tk.Label(brand, image=self.logo_small, bg=P.BG, bd=0).pack(side='left', padx=(0, px(10)))
        tk.Label(brand, text=APP_NAME, font=(UI_FONT, 17, 'bold'), bg=P.BG, fg=P.TEXT).pack(side='left')
        tk.Label(brand, text="Paste a repack link. It downloads and unpacks by itself.", font=(UI_FONT, 10),
                 bg=P.BG, fg=P.MUTED).pack(side='left', padx=(px(14), 0), pady=(px(6), 0))

        form = tk.Frame(page, bg=P.BG)
        form.columnconfigure(0, minsize=px(96))
        form.columnconfigure(1, weight=1)
        form.pack(fill='x')

        # --- link
        cell = self._form_row(form, "Link")
        buttons = tk.Frame(cell, bg=P.BG)
        buttons.pack(side='right', anchor='n', padx=(px(10), 0))
        FlatButton(buttons, "Paste", command=self.on_paste).pack(side='left', padx=(0, px(8)))
        self.btn_main = FlatButton(buttons, "Download", variant='primary', command=self.on_main_button, padx=26)
        self.btn_main.pack(side='left')
        wrap = Underlined(cell)
        wrap.pack(side='left', fill='x', expand=True)
        self.link_text = tk.Text(wrap.body, height=2, wrap='char', bd=0, relief='flat', bg=P.BG, fg=P.TEXT,
                                 insertbackground=P.TEXT, selectbackground=P.ACCENT_DIM,
                                 selectforeground=P.TEXT, highlightthickness=0, font=(UI_FONT, 10),
                                 padx=0, pady=px(4), undo=True)
        self.link_text.pack(fill='x')
        wrap.track(self.link_text)
        self.link_text.bind('<Return>', lambda e: (self.on_main_button(), 'break')[1])

        # --- folder
        cell = self._form_row(form, "Save to")
        self.dest_var = tk.StringVar(value=self.settings.get('dest') or default_download_dir())
        FlatButton(cell, "Browse", command=self.on_browse).pack(side='right', padx=(px(10), 0))
        Field(cell, textvariable=self.dest_var).pack(side='left', fill='x', expand=True)

        # --- options
        cell = self._form_row(form, "Options")
        row = tk.Frame(cell, bg=P.BG)
        row.pack(fill='x')
        tk.Label(row, text="Mirror", bg=P.BG, fg=P.MUTED, font=(UI_FONT, 10)).pack(side='left', padx=(0, px(8)))
        wrap, self.combo_mirror = self._combo(row, [AUTO, 'FileKeeper', 'Pixeldrain'], self.settings.get('mirror', AUTO), 20)
        wrap.pack(side='left')
        tk.Label(row, text="Connections per file", bg=P.BG, fg=P.MUTED,
                 font=(UI_FONT, 10)).pack(side='left', padx=(px(22), px(8)))
        wrap, self.combo_conns = self._combo(row, ['1', '2', '4', '8', '12', '16'],
                                             str(self.settings.get('connections', 8)), 3)
        wrap.pack(side='left')
        tk.Label(row, text="Files at once", bg=P.BG, fg=P.MUTED,
                 font=(UI_FONT, 10)).pack(side='left', padx=(px(22), px(8)))
        wrap, self.combo_files = self._combo(row, ['1', '2', '3', '4'], str(self.settings.get('files', 2)), 2)
        wrap.pack(side='left')

        row = tk.Frame(cell, bg=P.BG)
        row.pack(fill='x', pady=(px(8), 0))
        self.extract_var = tk.BooleanVar(value=self.settings.get('extract', True))
        self.delete_var = tk.BooleanVar(value=self.settings.get('delete_archives', True))
        self._check(row, "Extract when the download finishes", self.extract_var).pack(side='left')
        self._check(row, "Delete the archives after extracting", self.delete_var).pack(side='left', padx=(px(18), 0))

        self._rule(page, pady=(px(12), px(16)))

        # --- progress
        top = tk.Frame(page, bg=P.BG)
        top.pack(fill='x', pady=(0, px(10)))
        self.val_pct = tk.Label(top, text="0%", font=(MONO_FONT, 34, 'bold'), bg=P.BG, fg=P.TEXT)
        self.val_pct.pack(side='left', anchor='s')
        stats = tk.Frame(top, bg=P.BG)
        stats.pack(side='right', anchor='s', pady=(0, px(8)))
        self.val_files = self._stat(stats, "Parts", "0 / 0")
        self.val_speed = self._stat(stats, "Speed", "--")
        self.val_eta = self._stat(stats, "Time left", "--:--")
        self.val_size = self._stat(stats, "Downloaded", "0 B")
        self.val_conns = self._stat(stats, "Connections", "0")

        self.progress = ProgressLine(page)
        self.progress.pack(fill='x', pady=(0, px(10)))

        line = tk.Frame(page, bg=P.BG)
        line.pack(fill='x', pady=(0, px(12)))
        FlatButton(line, "Open folder", variant='ghost', command=self.on_open_folder,
                   padx=10, pady=4).pack(side='right')
        self.btn_extract = FlatButton(line, "Extract now", variant='ghost', command=self.on_extract_now,
                                      padx=10, pady=4)
        self.btn_extract.pack(side='right', padx=(0, px(4)))
        self.status_var = tk.StringVar(value="Ready.")
        self.lbl_status = tk.Label(line, textvariable=self.status_var, font=(UI_FONT, 10), bg=P.BG,
                                   fg=P.MUTED, anchor='w')
        self.lbl_status.pack(side='left', fill='x', expand=True)

        # --- activity log (packed first from the bottom so the parts list takes the slack)
        log_frame = tk.Frame(page, bg=P.BG)
        log_frame.pack(fill='x', side='bottom')
        self.log_text = tk.Text(log_frame, height=5, font=(MONO_FONT, 9), wrap='word', bg=P.BG, fg=P.TEXT,
                                relief='flat', bd=0, padx=0, pady=0, highlightthickness=0, state='disabled',
                                selectbackground=P.ACCENT_DIM, spacing1=2)
        log_scroll = ttk.Scrollbar(log_frame, orient='vertical', command=self.log_text.yview)
        self.log_text.configure(yscrollcommand=log_scroll.set)
        self.log_text.pack(side='left', fill='both', expand=True)
        log_scroll.pack(side='right', fill='y', padx=(px(6), 0))
        for tag, color in (('ts', P.FAINT), ('info', P.MUTED), ('ok', P.ACCENT), ('warn', P.AMBER), ('err', P.RED)):
            self.log_text.tag_configure(tag, foreground=color)
        tk.Frame(page, bg=P.LINE, height=1).pack(fill='x', side='bottom', pady=(px(10), px(10)))

        # --- parts list
        tree_frame = tk.Frame(page, bg=P.BG)
        tree_frame.pack(fill='both', expand=True)
        self.tree = ttk.Treeview(tree_frame, columns=('name', 'size', 'pct', 'status'), show='headings',
                                 selectmode='browse')
        for col, text, w, grow, anchor in (('name', 'Part', 380, True, 'w'), ('size', 'Size', 90, False, 'e'),
                                           ('pct', 'Progress', 80, False, 'e'), ('status', 'Status', 200, False, 'w')):
            self.tree.heading(col, text=text, anchor=anchor)
            self.tree.column(col, width=px(w), minwidth=px(70), anchor=anchor, stretch=grow)
        self.tree.tag_configure('alt', background=P.RAISED)
        self.tree.tag_configure('done', foreground=P.ACCENT)
        self.tree.tag_configure('failed', foreground=P.RED)
        scrollbar = ttk.Scrollbar(tree_frame, orient='vertical', command=self.tree.yview)
        self.tree.configure(yscrollcommand=scrollbar.set)
        self.tree.pack(side='left', fill='both', expand=True)
        scrollbar.pack(side='right', fill='y', padx=(px(6), 0))
        self.lbl_empty = tk.Label(tree_frame, text="Nothing queued yet.\nCopy a game page link from "
                                  "fitgirl-repacks.site, paste it above and press Download.",
                                  justify='center', font=(UI_FONT, 10), bg=P.BG, fg=P.MUTED)
        self.lbl_empty.place(relx=0.5, rely=0.5, anchor='center')

    # ------------------------------------------------------------------ helpers
    def log(self, message, level='info'):
        """Thread-safe append to the activity log."""
        def _append():
            self.log_text.configure(state='normal')
            self.log_text.insert('end', f"{time.strftime('%H:%M:%S')}  ", 'ts')
            self.log_text.insert('end', message + "\n", level)
            self.log_text.see('end')
            self.log_text.configure(state='disabled')
        self._ui(_append)

    def _ui(self, fn, *args):
        try:
            self.root.after(0, fn, *args)
        except (RuntimeError, tk.TclError):
            pass

    def _status(self, text, color=None):
        self.status_var.set(text)
        self.lbl_status.config(fg=color or P.MUTED)

    def _set_state(self, state):
        self.state = state
        if state == 'idle':
            self.btn_main.config(text="Download", variant='primary', state='normal')
        elif state == 'analysing':
            self.btn_main.config(text="Reading page", variant='primary', state='disabled')
        else:
            self.btn_main.config(text="Stop", variant='danger', state='normal')
        self.btn_extract.config(state='normal' if state == 'idle' else 'disabled')

    def _save_settings(self):
        self.settings.update(dest=self.dest_var.get().strip(), mirror=self.combo_mirror.get(), connections=int(self.combo_conns.get()),
                             files=int(self.combo_files.get()), extract=self.extract_var.get(),
                             delete_archives=self.delete_var.get())
        save_settings(self.settings)

    # --------------------------------------------------------------- handlers
    def on_paste(self):
        try:
            text = self.root.clipboard_get().strip()
        except tk.TclError:
            return
        if text:
            self.link_text.delete('1.0', 'end')
            self.link_text.insert('1.0', text)

    def on_browse(self):
        folder = filedialog.askdirectory(initialdir=self.dest_var.get())
        if folder:
            self.dest_var.set(os.path.normpath(folder))

    def on_open_folder(self):
        target = self.folder if self.folder and os.path.isdir(self.folder) else self.dest_var.get().strip()
        if os.path.isdir(target):
            os.startfile(target)

    def on_main_button(self):
        if self.state == 'downloading':
            self._status("Stopping. Progress is saved, press Download to resume.", P.AMBER)
            self.btn_main.config(state='disabled')
            self.engine.stop()
            return
        if self.state == 'extracting':
            self.extractor.cancel()
            return
        if self.state != 'idle':
            return

        text = self.link_text.get('1.0', 'end').strip()
        if not text:
            self._status("Paste a FitGirl repack link first.", P.AMBER)
            self.link_text.focus_set()
            return
        if self.parsed and text == self.parsed_text:
            self._start_download()
            return
        self._set_state('analysing')
        self._status("Reading the repack page...")
        threading.Thread(target=self._analyse_worker, args=(text,), daemon=True).start()

    def _analyse_worker(self, text):
        try:
            result = self.parser.parse_input(text)
        except Exception as exc:
            result = {'success': False, 'error': f"Could not read the page: {exc}"}
        self._ui(self._on_analysed, text, result)

    def _on_analysed(self, text, result):
        self._set_state('idle')
        if not result['success']:
            self._status(result['error'], P.RED)
            self.log(result['error'], 'err')
            return
        links = result['categorized_links']
        usable = [h for h in DOWNLOADABLE_HOSTS if h in links]
        if not usable:
            found = ", ".join(links) or "none"
            msg = f"No mirror on this page can be downloaded without a browser (found: {found})."
            self._status(msg, P.RED)
            self.log(msg, 'err')
            return
        self.parsed, self.parsed_text = result, text
        keep = self.combo_mirror.get()
        self.combo_mirror['values'] = [AUTO] + usable
        if keep not in usable and keep != AUTO:
            self.log(f"{keep} is not on this page, using {usable[0]} instead.", 'warn')
            self.combo_mirror.set(AUTO)
        self.log(f"{result['title']}: " + ", ".join(f"{h} ({len(links[h])} parts)" for h in usable))
        skipped = [h for h in links if h not in usable and 'Paste' not in h]
        if skipped:
            self.log("Not usable without a browser: " + ", ".join(skipped))
        self._start_download()

    # --------------------------------------------------------------- download
    def _start_download(self):
        links = self.parsed['categorized_links']
        mirror = self.combo_mirror.get()
        if mirror not in links:
            mirror = next(h for h in DOWNLOADABLE_HOSTS if h in links)
        items = links[mirror]

        base = self.dest_var.get().strip() or default_download_dir()
        self.folder = os.path.join(base, safe_name(self.parsed['title']))
        try:
            os.makedirs(self.folder, exist_ok=True)
        except OSError as exc:
            self._status(f"Cannot create the folder: {exc}", P.RED)
            return
        self._save_settings()

        self.engine = DownloadEngine(items, self.folder, self.parser.resolve,
                                     connections=int(self.combo_conns.get()),
                                     parallel_files=int(self.combo_files.get()), log=self.log)
        self.tree.delete(*self.tree.get_children())
        self._rows = {}
        for i, job in enumerate(self.engine.jobs):
            self.tree.insert('', 'end', iid=str(i), values=(job.name, '', '', job.status),
                             tags=('alt',) if i % 2 else ())
        self.lbl_empty.place_forget()

        self._speed, self._last_bytes, self._last_tick = 0.0, None, time.time()
        self._started = time.time()
        self._set_state('downloading')
        self._status(f"Downloading {len(items)} parts from {mirror} into {self.folder}", P.ACCENT)
        self.log(f"Downloading {len(items)} parts from {mirror} to {self.folder}")
        self.engine.start()
        self.root.after(TICK_MS, self._tick)

    def _tick(self):
        engine = self.engine
        if engine is None or self.state != 'downloading':
            return
        snap = engine.snapshot()
        now = time.time()
        if self._last_bytes is None:        # first tick: resumed bytes are not speed
            self._last_bytes = snap['done_bytes']
        dt = max(now - self._last_tick, 0.001)
        inst = max(0, snap['done_bytes'] - self._last_bytes) / dt
        self._speed = inst if self._speed == 0 else 0.8 * self._speed + 0.2 * inst
        self._last_bytes, self._last_tick = snap['done_bytes'], now

        total = snap['total_bytes']
        if total:
            pct = min(100.0, snap['done_bytes'] / total * 100)
        else:
            pct = snap['files_done'] / max(1, snap['files_total']) * 100
        self.progress.set(pct)
        self.val_pct.config(text=f"{pct:.0f}%")
        self.val_files.config(text=f"{snap['files_done']} / {snap['files_total']}")
        self.val_speed.config(text=f"{format_bytes(self._speed)}/s" if self._speed > 1024 else "--")
        left = (total - snap['done_bytes']) / self._speed if total and self._speed > 50 * 1024 else 0
        self.val_eta.config(text=format_time(left) if left > 0 else "--:--")
        self.val_size.config(text=format_bytes(snap['done_bytes']) +
                             (f" / {'' if snap['exact'] else '~'}{format_bytes(total)}" if total else ""))
        self.val_conns.config(text=str(snap['connections']))
        self._refresh_rows()

        if engine.finished.is_set():
            self._on_engine_done()
        else:
            self.root.after(TICK_MS, self._tick)

    def _refresh_rows(self):
        active = None
        for i, job in enumerate(self.engine.jobs):
            pct = f"{job.done / job.size * 100:.0f}%" if job.size else ""
            status = job.status
            if status == FAILED and job.error:
                status = f"Failed: {job.error}"
            elif status == DOWNLOADING and job.conns:
                status = f"Downloading ({job.conns})"
            values = (job.name, format_bytes(job.size) if job.size else "", pct, status)
            if self._rows.get(i) != values:
                self._rows[i] = values
                tags = ['alt'] if i % 2 else []
                if job.status == DONE:
                    tags.append('done')
                elif job.status == FAILED:
                    tags.append('failed')
                self.tree.item(str(i), values=values, tags=tags)
            if active is None and job.status in (DOWNLOADING, RESOLVING):
                active = i
        if active is not None and not self.tree.selection():
            self.tree.see(str(active))

    def _on_engine_done(self):
        engine = self.engine
        self._refresh_rows()
        self.val_speed.config(text="--")
        self.val_eta.config(text="--:--")
        self.val_conns.config(text="0")
        elapsed = format_time(time.time() - self._started)
        if engine.stop_event.is_set():
            self._set_state('idle')
            self._status("Stopped. Press Download to carry on where it left off.", P.AMBER)
            self.log("Stopped. Partial files are kept and will resume.", 'warn')
            return
        failed = [j for j in engine.jobs if j.status == FAILED]
        if failed:
            self._set_state('idle')
            self._status(f"{len(failed)} of {len(engine.jobs)} parts failed. Press Download to retry just those, "
                         "or pick another mirror.", P.RED)
            self.log(f"{len(failed)} part(s) failed: {failed[0].error}", 'err')
            return

        self.progress.set(100)
        self.val_pct.config(text="100%")
        self.log(f"All {len(engine.jobs)} parts downloaded in {elapsed}.", 'ok')
        if self.extract_var.get() and self.extractor.tool_path and self.extractor.archive_sets(self.folder):
            self._start_extraction(self.folder)
        else:
            self._set_state('idle')
            self._status(f"Download complete: {self.folder}", P.ACCENT)

    # -------------------------------------------------------------- extraction
    def on_extract_now(self):
        if self.state != 'idle':
            return
        folder = self.folder if self.folder and os.path.isdir(self.folder) else None
        if not folder or not self.extractor.archive_sets(folder):
            folder = filedialog.askdirectory(initialdir=self.dest_var.get(),
                                             title="Folder with the downloaded archives")
            if not folder:
                return
            folder = os.path.normpath(folder)
        if not self.extractor.tool_path:
            messagebox.showwarning("7-Zip not found", "Install 7-Zip to extract archives.")
            return
        if not self.extractor.archive_sets(folder):
            self._status("No archives to extract in that folder.", P.AMBER)
            return
        self.folder = folder
        self._start_extraction(folder)

    def _start_extraction(self, folder):
        self._set_state('extracting')
        self._save_settings()
        self.progress.set(0)
        self.val_pct.config(text="0%")
        self._status("Extracting...", P.AMBER)
        delete_after = self.delete_var.get()

        def work():
            ok, msg = self.extractor.extract(
                folder, delete_after=delete_after, log=self.log,
                on_progress=lambda pct, text: self._ui(self._extraction_progress, pct, text))
            self._ui(self._extraction_done, folder, ok, msg)
        threading.Thread(target=work, daemon=True).start()

    def _extraction_progress(self, pct, text):
        if self.state != 'extracting':
            return
        self.progress.set(pct)
        self.val_pct.config(text=f"{pct:.0f}%")
        self._status(f"Extracting {text[:90]}", P.AMBER)

    def _extraction_done(self, folder, ok, msg):
        self._set_state('idle')
        if ok:
            self.progress.set(100)
            self.val_pct.config(text="100%")
            has_setup = os.path.exists(os.path.join(folder, "setup.exe"))
            done = "Ready. Run setup.exe in the folder to install." if has_setup else "Extraction finished."
            self._status(done, P.ACCENT)
            self.log(f"{msg} {folder}", 'ok')
            self.root.bell()
        else:
            self._status(msg, P.RED)
            self.log(msg, 'err')

    def _on_close(self):
        if self.state in ('downloading', 'extracting'):
            what = ("The download is still running. Progress is saved and it resumes next time."
                    if self.state == 'downloading' else "Extraction is still running and will be cancelled.")
            if not messagebox.askyesno("Quit?", f"{what}\n\nQuit now?"):
                return
            if self.engine:
                self.engine.stop()
                self.engine.wait(4)
            self.extractor.cancel()
        try:
            self._save_settings()
        except (ValueError, tk.TclError):
            pass
        self.root.destroy()


def main():
    if sys.platform == "win32":
        try:
            import ctypes
            ctypes.windll.shcore.SetProcessDpiAwareness(1)
        except Exception:
            pass
        try:
            import ctypes
            ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("FitGirlDownloader.App")
        except Exception:
            pass
    root = tk.Tk()
    DownloaderApp(root)
    root.mainloop()


if __name__ == "__main__":
    main()
