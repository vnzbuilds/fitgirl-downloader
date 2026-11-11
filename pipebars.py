"""
Soft 3D "pipe" progress bars in the style of IDM's download window, in a muted jade on a dark track.

Everything is plain Tk canvas rectangles stacked in many thin bands, so gradients look smooth and
there is no image dependency. Items are created once and moved with coords(), never recreated per tick.
"""
import tkinter as tk
import tkinter.font as tkfont

BG, RAISED, SELECTED = '#0b0d10', '#12161c', '#1b222d'
TEXT, MUTED, FAINT = '#e8eaed', '#8a919c', '#5c636e'
DONE, RED = '#86c9a8', '#ef6b63'
BANDS = 10


def _lerp(stops, t):
    for (t0, c0), (t1, c1) in zip(stops, stops[1:]):
        if t <= t1:
            k = (t - t0) / (t1 - t0) if t1 > t0 else 0.0
            return tuple(int(c0[i] + (c1[i] - c0[i]) * k) for i in range(3))
    return stops[-1][1]


def _ramp(stops, n=BANDS):
    out = []
    for i in range(n):
        r, g, b = _lerp(stops, i / (n - 1))
        out.append(f'#{r:02x}{g:02x}{b:02x}')
    return out


def _rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


# Dark glass track with a faint top highlight; jade pipe lit from above.
TRACK = _ramp([(0.0, _rgb('#343b48')), (0.18, _rgb('#2a303b')), (0.7, _rgb('#1b2029')), (1.0, _rgb('#222833'))])
FILL = _ramp([(0.0, _rgb('#9fe6c8')), (0.25, _rgb('#5cc49c')), (0.6, _rgb('#3a9f7c')), (1.0, _rgb('#27705a'))])
EDGE = '#3b4352'
START_TICK = '#d9696a'      # where a connection began, as in IDM
POS_TICK = '#f4f6f8'        # where it is writing now


def _bands(c, colors, tags):
    return [c.create_rectangle(0, 0, 0, 0, fill=col, width=0, tags=tags) for col in colors]


def _place(c, ids, x0, y0, x1, y1):
    if x1 - x0 < 1 or y1 - y0 < 1:
        for i in ids:
            c.itemconfigure(i, state='hidden')
        return
    n, h = len(ids), y1 - y0
    for k, i in enumerate(ids):
        c.coords(i, x0, y0 + round(h * k / n), x1, y0 + round(h * (k + 1) / n))
        c.itemconfigure(i, state='normal')


class Pipe:
    """One bar on a canvas: a dark glass track plus any number of jade pipe segments."""

    def __init__(self, canvas, tags=()):
        self.c = canvas
        self.tags = tuple(tags)
        self.track = _bands(canvas, TRACK, self.tags)
        self.border = canvas.create_rectangle(0, 0, 0, 0, outline=EDGE, width=1, tags=self.tags)
        self.pool = []
        self.geom = (0, 0, 0, 0)

    def layout(self, x0, y0, x1, y1):
        self.geom = (x0, y0, x1, y1)
        _place(self.c, self.track, x0, y0, x1, y1)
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
                _place(self.c, fill, 0, 0, 0, 0)
                self.c.itemconfigure(start, state='hidden')
                self.c.itemconfigure(now, state='hidden')
                continue
            a, p, e = segments[k]
            xa = x0 + round(w * a)
            xp = x0 + round(w * p)
            _place(self.c, fill, max(xa, x0 + 1), y0 + 1, min(xp, x1 - 1), y1 - 1)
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
        self._frame = self.create_rectangle(0, 0, 0, 0, outline='#c9ced8', width=1, state='hidden')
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
        for i in range(len(self._pipes)):
            x0, x1 = self._geom(i)
            if x0 - 1 <= e.x <= x1 + 1:
                self._on_select(i)
                return


class FlatScrollbar(tk.Canvas):
    """Slim scrollbar with a rounded thumb that is easy to see and grab. Works with any yview widget."""
    TRACK, THUMB, HOVER, DRAG = '#161a21', '#556074', '#7a869c', '#9aa6bb'

    def __init__(self, parent, command, width=10, on_user=None):
        super().__init__(parent, width=width, height=1, bg=self.TRACK, highlightthickness=0, bd=0, cursor='arrow')
        self._thick = width
        self._cmd = command
        self._on_user = on_user
        self._lo, self._hi = 0.0, 1.0
        self._grab = None
        self._hover = False
        self._thumb = self.create_line(0, 0, 0, 0, width=width - 4, capstyle='round', fill=self.THUMB,
                                       state='hidden')
        self.bind('<Configure>', lambda e: self._draw())
        self.bind('<Enter>', lambda e: self._set_hover(True))
        self.bind('<Leave>', lambda e: self._set_hover(False))
        self.bind('<ButtonPress-1>', self._press)
        self.bind('<B1-Motion>', self._motion)
        self.bind('<ButtonRelease-1>', self._release)

    def set(self, lo, hi):
        self._lo, self._hi = float(lo), float(hi)
        self._draw()

    def _span(self):
        h = max(1, self.winfo_height())
        y0, y1 = self._lo * h, self._hi * h
        min_len = max(30, self._thick * 3)
        if y1 - y0 < min_len:
            y1 = min(h, y0 + min_len)
            y0 = y1 - min_len
        return h, y0, y1

    def _draw(self):
        if self._hi - self._lo >= 0.9999:
            self.itemconfigure(self._thumb, state='hidden')
            return
        h, y0, y1 = self._span()
        pad = self._thick // 2
        self.coords(self._thumb, self._thick // 2, y0 + pad - 1, self._thick // 2, y1 - pad + 1)
        self.itemconfigure(self._thumb, state='normal',
                           fill=self.DRAG if self._grab is not None else self.HOVER if self._hover else self.THUMB)

    def _set_hover(self, on):
        self._hover = on
        self._draw()

    def _notify(self):
        if self._on_user:
            self._on_user()

    def _press(self, e):
        if self._hi - self._lo >= 0.9999:
            return
        self._notify()
        h, y0, y1 = self._span()
        if y0 <= e.y <= y1:
            self._grab = e.y - y0
        else:
            self._cmd('scroll', -1 if e.y < y0 else 1, 'pages')
        self._draw()

    def _motion(self, e):
        if self._grab is None:
            return
        self._notify()
        h = max(1, self.winfo_height())
        self._cmd('moveto', max(0.0, min(1.0, (e.y - self._grab) / h)))

    def _release(self, e):
        self._grab = None
        self._draw()


class FileList(tk.Frame):
    """Scrollable list with a pipe bar in every row: name, size, bar, percent, status."""
    ROW = 28

    def __init__(self, parent, ui_font, scale=1.0, on_select=None):
        super().__init__(parent, bg=BG)
        self.scale = scale
        self.row_h = round(self.ROW * scale)
        self._font = tkfont.Font(family=ui_font, size=9)
        self._on_select = on_select
        self.pinned = False             # True once the user scrolls by hand: stop auto-following
        self.canvas = tk.Canvas(self, bg=BG, highlightthickness=0, bd=0, yscrollincrement=self.row_h)
        self.scroll = FlatScrollbar(self, self._scroll_command, width=round(11 * scale), on_user=self._pin)
        self.canvas.configure(yscrollcommand=self.scroll.set)
        self.canvas.pack(side='left', fill='both', expand=True)
        self.scroll.pack(side='right', fill='y', padx=(round(8 * scale), 0))
        self.rows, self.names, self._sel = [], [], None
        self.canvas.bind('<Configure>', lambda e: self._layout())
        self.canvas.bind('<Button-1>', self._click)
        for w in (self.canvas, self.scroll):
            w.bind('<Enter>', lambda e: self.canvas.bind_all('<MouseWheel>', self._wheel), add='+')
            w.bind('<Leave>', lambda e: self.canvas.unbind_all('<MouseWheel>'), add='+')

    def _pin(self):
        self.pinned = True

    def _scroll_command(self, *args):
        self.canvas.yview(*args)

    def _wheel(self, e):
        self.pinned = True
        self.canvas.yview_scroll(-1 if e.delta > 0 else 1, 'units')

    def set_rows(self, names):
        self.canvas.delete('all')
        self.names, self.rows, self._sel, self.pinned = list(names), [], None, False
        for i, name in enumerate(names):
            tag = (f'r{i}',)
            bg = self.canvas.create_rectangle(0, 0, 0, 0, fill=RAISED if i % 2 else BG, width=0, tags=tag)
            nm = self.canvas.create_text(0, 0, text=name, anchor='w', fill=TEXT, font=self._font, tags=tag)
            sz = self.canvas.create_text(0, 0, text='', anchor='e', fill=MUTED, font=self._font, tags=tag)
            pipe = Pipe(self.canvas, tags=tag)
            pct = self.canvas.create_text(0, 0, text='', anchor='e', fill=MUTED, font=self._font, tags=tag)
            st = self.canvas.create_text(0, 0, text='Queued', anchor='w', fill=MUTED, font=self._font, tags=tag)
            self.rows.append({'bg': bg, 'nm': nm, 'sz': sz, 'pipe': pipe, 'pct': pct, 'st': st,
                              'state': None, 'alt': i % 2, 'frac': 0.0})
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
        status_w, pct_w, bar_w, size_w, pad = round(150 * s), round(40 * s), round(180 * s), round(72 * s), round(10 * s)
        stat_x = w - pad - status_w
        pct_r = stat_x - pad
        bar1 = pct_r - pct_w - round(6 * s)
        bar0 = bar1 - bar_w
        size_r = bar0 - pad
        name_w = size_r - size_w - 2 * pad
        bar_h = round(14 * s)
        for i, r in enumerate(self.rows):
            y, h = i * self.row_h, self.row_h
            mid = y + h // 2
            self.canvas.coords(r['bg'], 0, y, w, y + h)
            self.canvas.coords(r['nm'], pad, mid)
            self.canvas.itemconfigure(r['nm'], text=self._fit(self.names[i], max(name_w, 40)))
            self.canvas.coords(r['sz'], size_r, mid)
            top = y + (h - bar_h) // 2
            r['pipe'].layout(bar0, top, bar1, top + bar_h)
            r['pipe'].set_segments([(0, r['frac'], 1)])
            self.canvas.coords(r['pct'], pct_r, mid)
            self.canvas.coords(r['st'], stat_x, mid)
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
        c.itemconfigure(r['pct'], text=label, fill=TEXT if kind == 'active' else MUTED)
        c.itemconfigure(r['st'], text=status, fill={'done': DONE, 'failed': RED, 'active': TEXT}.get(kind, MUTED))
        r['pipe'].set_segments([(0, frac, 1)])

    def select(self, index):
        self._sel = index
        for i, r in enumerate(self.rows):
            self.canvas.itemconfigure(r['bg'], fill=SELECTED if i == index else (RAISED if r['alt'] else BG))

    def follow(self, index):
        """Bring a row into view on the app's own initiative, unless the user took over scrolling."""
        if not self.pinned:
            self.see(index)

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
