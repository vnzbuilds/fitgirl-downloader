"""
Glossy 3D "pipe" progress bars in the style of IDM's download window, drawn in green.

Everything is plain Tk canvas rectangles stacked in horizontal bands, so there is no image
dependency. Items are created once and moved with coords(), never recreated per tick.
"""
import tkinter as tk
import tkinter.font as tkfont

TRACK = ('#ffffff', '#e7edf8', '#c3cee3', '#aebbd5', '#d8e0ef')
TRACK_FR = (0.22, 0.20, 0.16, 0.16, 0.26)
FILL = ('#d6ffea', '#86f2c3', '#34d092', '#17a06b', '#0a6a46')
FILL_FR = (0.20, 0.20, 0.20, 0.20, 0.20)
EDGE = '#56627c'
START_TICK = '#d93232'      # where a connection began, as in IDM
POS_TICK = '#04281c'        # where it is writing now

BG, RAISED, SELECTED = '#0b0d10', '#14181e', '#123a2d'
TEXT, MUTED, ACCENT, RED = '#e8eaed', '#8a919c', '#3ddc97', '#ef6b63'
INK = '#06231a'


def _bands(c, colors, tags):
    return [c.create_rectangle(0, 0, 0, 0, fill=col, width=0, tags=tags) for col in colors]


def _place(c, ids, fractions, x0, y0, x1, y1):
    if x1 - x0 < 1 or y1 - y0 < 1:
        for i in ids:
            c.itemconfigure(i, state='hidden')
        return
    h, acc, top = y1 - y0, 0.0, y0
    for n, (i, f) in enumerate(zip(ids, fractions)):
        acc += f
        bottom = y1 if n == len(ids) - 1 else y0 + round(h * acc)
        c.coords(i, x0, top, x1, bottom)
        c.itemconfigure(i, state='normal')
        top = bottom


class Pipe:
    """One bar on a canvas: a pale glass track plus any number of green pipe segments."""

    def __init__(self, canvas, tags=()):
        self.c = canvas
        self.tags = tuple(tags)
        self.track = _bands(canvas, TRACK, self.tags)
        self.border = canvas.create_rectangle(0, 0, 0, 0, outline=EDGE, width=1, tags=self.tags)
        self.pool = []
        self.geom = (0, 0, 0, 0)

    def layout(self, x0, y0, x1, y1):
        self.geom = (x0, y0, x1, y1)
        _place(self.c, self.track, TRACK_FR, x0, y0, x1, y1)
        self.c.coords(self.border, x0, y0, x1 - 1, y1 - 1)

    def _grow(self, n):
        while len(self.pool) < n:
            fill = _bands(self.c, FILL, self.tags)
            start = self.c.create_rectangle(0, 0, 0, 0, fill=START_TICK, width=0, tags=self.tags, state='hidden')
            now = self.c.create_rectangle(0, 0, 0, 0, fill=POS_TICK, width=0, tags=self.tags, state='hidden')
            self.pool.append((fill, start, now))
            self.c.tag_raise(self.border)

    def set_segments(self, segments, ticks=False):
        """segments: (start, position, end) as fractions of the bar. Fill runs start to position."""
        x0, y0, x1, y1 = self.geom
        w = x1 - x0
        self._grow(len(segments))
        for k, (fill, start, now) in enumerate(self.pool):
            if k >= len(segments):
                _place(self.c, fill, FILL_FR, 0, 0, 0, 0)
                self.c.itemconfigure(start, state='hidden')
                self.c.itemconfigure(now, state='hidden')
                continue
            a, p, e = segments[k]
            xa = x0 + round(w * a)
            xp = x0 + round(w * p)
            _place(self.c, fill, FILL_FR, max(xa, x0 + 1), y0 + 1, min(xp, x1 - 1), y1 - 1)
            if ticks:
                self.c.coords(start, xa, y0 + 1, xa + 2, y1 - 1)
                self.c.itemconfigure(start, state='normal')
                if p < e - 1e-9 and xp > xa:
                    self.c.coords(now, xp - 1, y0 + 1, xp + 1, y1 - 1)
                    self.c.itemconfigure(now, state='normal')
                else:
                    self.c.itemconfigure(now, state='hidden')
            else:
                self.c.itemconfigure(start, state='hidden')
                self.c.itemconfigure(now, state='hidden')


class PipeProgress(tk.Canvas):
    """Single full-width bar with an eased fill. Drop-in for a 0..100 progress line."""

    def __init__(self, parent, height=22):
        self._h = height
        super().__init__(parent, height=height, bg=BG, highlightthickness=0, bd=0)
        self.pipe = Pipe(self)
        self._target = self._shown = 0.0
        self._job = None
        self.bind('<Configure>', lambda e: self._layout())

    def _layout(self):
        self.pipe.layout(0, 0, self.winfo_width(), self._h)
        self.pipe.set_segments([(0, self._shown / 100, 1)])

    def set(self, value):
        self._target = max(0.0, min(100.0, float(value)))
        if self._target < self._shown:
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


class CutBar(tk.Canvas):
    """The IDM 'start positions and progress by connections' strip: one pipe cut at every connection."""

    def __init__(self, parent, height=22):
        self._h = height
        super().__init__(parent, height=height, bg=BG, highlightthickness=0, bd=0)
        self.pipe = Pipe(self)
        self._segs = []
        self.bind('<Configure>', lambda e: self._layout())

    def _layout(self):
        self.pipe.layout(0, 0, self.winfo_width(), self._h)
        self.pipe.set_segments(self._segs, ticks=True)

    def set(self, segments):
        if segments != self._segs:
            self._segs = segments
            self.pipe.set_segments(segments, ticks=True)


class FileMap(tk.Canvas):
    """One small pipe per file. Click a block to inspect that file."""

    def __init__(self, parent, on_select, height=14):
        self._h = height
        super().__init__(parent, height=height, bg=BG, highlightthickness=0, bd=0, cursor='hand2')
        self._on_select = on_select
        self._pipes, self._fracs, self._sel = [], [], None
        self._frame = self.create_rectangle(0, 0, 0, 0, outline=TEXT, width=1, state='hidden')
        self.bind('<Configure>', lambda e: self._layout())
        self.bind('<Button-1>', self._click)

    def set_count(self, n):
        for item in self.find_all():
            if item != self._frame:
                self.delete(item)
        self._pipes = [Pipe(self, tags=(f'b{i}',)) for i in range(n)]
        self._fracs = [None] * n
        self._sel = None
        self.itemconfigure(self._frame, state='hidden')
        self._layout()

    def _geom(self, i):
        n = len(self._pipes)
        gap = 2 if self.winfo_width() > n * 6 else 1
        bw = (self.winfo_width() - gap * (n - 1)) / n
        x0 = round(i * (bw + gap))
        return x0, max(x0 + 1, round(x0 + bw))

    def _layout(self):
        if not self._pipes or self.winfo_width() < 2:
            return
        for i, pipe in enumerate(self._pipes):
            x0, x1 = self._geom(i)
            pipe.layout(x0, 0, x1, self._h)
            pipe.set_segments([(0, self._fracs[i] or 0.0, 1)])
        self.select(self._sel)

    def set_progress(self, fractions):
        for i, f in enumerate(fractions[:len(self._pipes)]):
            if self._fracs[i] != f:
                self._fracs[i] = f
                self._pipes[i].set_segments([(0, f, 1)])

    def select(self, index):
        self._sel = index
        if index is None or not 0 <= index < len(self._pipes):
            self.itemconfigure(self._frame, state='hidden')
            return
        x0, x1 = self._geom(index)
        self.coords(self._frame, x0 - 1, 0, x1, self._h - 1)
        self.itemconfigure(self._frame, state='normal')
        self.tag_raise(self._frame)

    def _click(self, e):
        n = len(self._pipes)
        if not n:
            return
        for i in range(n):
            x0, x1 = self._geom(i)
            if x0 - 1 <= e.x <= x1 + 1:
                self._on_select(i)
                return


class FileList(tk.Frame):
    """Scrollable list with a pipe bar in every row: name, size, progress bar, status."""
    ROW = 28

    def __init__(self, parent, ui_font, scale=1.0, on_select=None):
        super().__init__(parent, bg=BG)
        self.scale = scale
        self.row_h = round(self.ROW * scale)
        self._font = tkfont.Font(family=ui_font, size=9)
        self._on_select = on_select
        self.canvas = tk.Canvas(self, bg=BG, highlightthickness=0, bd=0, yscrollincrement=self.row_h)
        self.scroll = tk.Scrollbar(self, orient='vertical', command=self.canvas.yview, width=round(8 * scale),
                                   bg='#222730', troughcolor=BG, bd=0, relief='flat', highlightthickness=0,
                                   activebackground=MUTED)
        self.canvas.configure(yscrollcommand=self.scroll.set)
        self.canvas.pack(side='left', fill='both', expand=True)
        self.scroll.pack(side='right', fill='y', padx=(round(6 * scale), 0))
        self.rows, self.names, self._sel = [], [], None
        self.canvas.bind('<Configure>', lambda e: self._layout())
        self.canvas.bind('<Button-1>', self._click)
        self.canvas.bind('<Enter>', lambda e: self.canvas.bind_all('<MouseWheel>', self._wheel))
        self.canvas.bind('<Leave>', lambda e: self.canvas.unbind_all('<MouseWheel>'))

    def _wheel(self, e):
        self.canvas.yview_scroll(-1 if e.delta > 0 else 1, 'units')

    def set_rows(self, names):
        self.canvas.delete('all')
        self.names, self.rows, self._sel = list(names), [], None
        for i, name in enumerate(names):
            tag = (f'r{i}',)
            bg = self.canvas.create_rectangle(0, 0, 0, 0, fill=RAISED if i % 2 else BG, width=0, tags=tag)
            nm = self.canvas.create_text(0, 0, text=name, anchor='w', fill=TEXT, font=self._font, tags=tag)
            sz = self.canvas.create_text(0, 0, text='', anchor='e', fill=MUTED, font=self._font, tags=tag)
            pipe = Pipe(self.canvas, tags=tag)
            pct = self.canvas.create_text(0, 0, text='', anchor='center', fill=INK, font=self._font, tags=tag)
            st = self.canvas.create_text(0, 0, text='Queued', anchor='w', fill=MUTED, font=self._font, tags=tag)
            self.rows.append({'bg': bg, 'nm': nm, 'sz': sz, 'pipe': pipe, 'pct': pct, 'st': st,
                              'state': None, 'alt': i % 2})
        self.canvas.yview_moveto(0)
        self._layout()

    def _fit(self, text, width):
        if self._font.measure(text) <= width:
            return text
        tail = text[-16:]
        head = text
        while head and self._font.measure(head + '...' + tail) > width:
            head = head[:-1]
        return head + '...' + tail

    def _layout(self):
        w = self.canvas.winfo_width()
        n = len(self.rows)
        s = self.scale
        self.canvas.configure(scrollregion=(0, 0, w, n * self.row_h))
        status_w, bar_w, size_w, pad = round(150 * s), round(190 * s), round(74 * s), round(10 * s)
        stat_x = w - pad - status_w
        bar1 = stat_x - pad
        bar0 = bar1 - bar_w
        size_r = bar0 - pad
        name_w = size_r - size_w - 2 * pad
        for i, r in enumerate(self.rows):
            y, h = i * self.row_h, self.row_h
            self.canvas.coords(r['bg'], 0, y, w, y + h)
            self.canvas.coords(r['nm'], pad, y + h // 2)
            self.canvas.itemconfigure(r['nm'], text=self._fit(self.names[i], max(name_w, 40)))
            self.canvas.coords(r['sz'], size_r, y + h // 2)
            bar_h = round(16 * s)
            top = y + (h - bar_h) // 2
            r['pipe'].layout(bar0, top, bar1, top + bar_h)
            r['pipe'].set_segments([(0, r.get('frac') or 0.0, 1)])
            self.canvas.coords(r['pct'], (bar0 + bar1) // 2, y + h // 2)
            self.canvas.tag_raise(r['pct'])
            self.canvas.coords(r['st'], stat_x, y + h // 2)
        self.select(self._sel)

    def update_row(self, i, size, frac, label, status, kind):
        r = self.rows[i]
        state = (size, frac, label, status, kind)
        if r['state'] == state:
            return
        r['state'] = state
        r['frac'] = frac
        c = self.canvas
        c.itemconfigure(r['sz'], text=size)
        c.itemconfigure(r['pct'], text=label)
        c.itemconfigure(r['st'], text=status, fill={'done': ACCENT, 'failed': RED, 'active': TEXT}.get(kind, MUTED))
        r['pipe'].set_segments([(0, frac, 1)])
        c.tag_raise(r['pct'])

    def select(self, index):
        self._sel = index
        for i, r in enumerate(self.rows):
            self.canvas.itemconfigure(r['bg'], fill=SELECTED if i == index else (RAISED if r['alt'] else BG))

    def see(self, index):
        if not 0 <= index < len(self.rows):
            return
        total = len(self.rows) * self.row_h
        top, ch = index * self.row_h, self.canvas.winfo_height()
        y0 = self.canvas.canvasy(0)
        if top < y0:
            self.canvas.yview_moveto(top / total)
        elif top + self.row_h > y0 + ch:
            self.canvas.yview_moveto(max(0, (top + self.row_h - ch) / total))

    def _click(self, e):
        i = int(self.canvas.canvasy(e.y) // self.row_h)
        if 0 <= i < len(self.rows) and self._on_select:
            self._on_select(i)
