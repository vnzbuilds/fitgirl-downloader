"""
Built-in segmented downloader: several files at once, several connections per file.

Each file is split into byte ranges fetched in parallel into "<name>.part". Progress is kept in
"<name>.part.json", so a stopped or crashed download resumes where it left off. A worker that runs
out of work takes over half of the largest unfinished range, so slow connections never hold a file
back. Expired links are re-resolved through `resolver(item)` and the transfer carries on.

Nothing is accepted on trust: the first bytes of every file are checked, so an ads page or an HTML
error served in place of the archive fails the part instead of being saved as a broken .rar.
"""
import json
import os
import re
import shutil
import threading
import time
from concurrent.futures import ThreadPoolExecutor

import requests
from requests.adapters import HTTPAdapter

from fitgirl_parser import HEADERS, referer_for

CHUNK = 256 * 1024
MIN_SPLIT = 4 * 1024 * 1024         # do not split ranges smaller than this
SAVE_EVERY = 2.0                    # seconds between resume-state writes
WORKER_TRIES = 6                    # consecutive failures before one connection gives up
FILE_ROUNDS = 3                     # whole-file attempts (each resumes from saved state)
EXPIRED = (401, 403, 404, 410)
TIMEOUT = (12, 40)

QUEUED, RESOLVING, DOWNLOADING, DONE, FAILED, STOPPED = (
    'Queued', 'Getting link', 'Downloading', 'Done', 'Failed', 'Stopped')


class Retry(Exception):
    """Transient problem; the range is released and tried again."""


class Fatal(Exception):
    """This file cannot be downloaded; the message is shown to the user."""


class _Stopped(Exception):
    pass


def looks_like_html(head):
    h = head.lstrip()[:16].lower()
    return h.startswith((b'<!doctype', b'<html', b'<head', b'<?xml', b'<body', b'<script'))


def check_signature(name, head):
    """Reject web pages and, for known archive types, anything without the right magic bytes."""
    if looks_like_html(head):
        raise Fatal("the host sent a web page instead of the file")
    low = name.lower()
    if low.endswith('.rar') and len(head) >= 4 and not head.startswith(b'Rar!'):
        raise Fatal("the host sent data that is not a RAR archive")
    if low.endswith('.7z') and len(head) >= 2 and not head.startswith(b'7z'):
        raise Fatal("the host sent data that is not a 7z archive")
    if low.endswith('.zip') and len(head) >= 2 and not head.startswith(b'PK'):
        raise Fatal("the host sent data that is not a ZIP archive")


class Segment:
    __slots__ = ('start', 'end', 'pos', 'owned')

    def __init__(self, start, end, pos=None):
        self.start, self.end = start, end       # end is exclusive
        self.pos = start if pos is None else pos
        self.owned = False

    @property
    def left(self):
        return self.end - self.pos


class FileJob:
    def __init__(self, item, dest_dir):
        self.item = item
        self.name = item.get('filename') or 'fitgirl_part.bin'
        self.path = os.path.join(dest_dir, self.name)
        self.part_path = self.path + '.part'
        self.state_path = self.path + '.part.json'
        self.url = item.get('direct')
        self.url_lock = threading.Lock()
        self.lock = threading.Lock()
        self.size = None
        self.done = 0
        self.conns = 0
        self.status = QUEUED
        self.error = ''
        self.segments = []
        self.last_error = ''
        self.fatal = False

    def view(self):
        """Snapshot for the UI: [(start, position, end, active)] per connection range, by start."""
        with self.lock:
            segs = [(g.start, g.pos, g.end, g.owned) for g in self.segments]
        if not segs and self.size:
            segs = [(0, self.size if self.status == DONE else self.done, self.size,
                     self.status == DOWNLOADING and self.conns > 0)]
        return sorted(segs)


class DownloadEngine:
    def __init__(self, items, dest_dir, resolver, connections=8, parallel_files=2, log=None):
        self.dest_dir = dest_dir
        self.resolver = resolver
        self.connections = max(1, int(connections))
        self.parallel_files = max(1, int(parallel_files))
        self.log = log or (lambda msg, level='info': None)
        self.jobs = [FileJob(item, dest_dir) for item in items]
        self.stop_event = threading.Event()
        self.finished = threading.Event()
        self._responses = set()
        self._resp_lock = threading.Lock()
        self._thread = None
        self.session = requests.Session()
        pool = self.connections * self.parallel_files + 8
        for scheme in ('https://', 'http://'):
            self.session.mount(scheme, HTTPAdapter(pool_connections=8, pool_maxsize=pool))

    # --------------------------------------------------------------- control
    def start(self):
        os.makedirs(self.dest_dir, exist_ok=True)
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def stop(self):
        """Stop quickly; partial files keep their resume state."""
        self.stop_event.set()
        with self._resp_lock:
            responses = list(self._responses)
        for r in responses:
            try:
                r.close()
            except Exception:
                pass

    def wait(self, timeout=None):
        return self.finished.wait(timeout)

    @property
    def ok(self):
        return all(j.status == DONE for j in self.jobs)

    def snapshot(self):
        jobs = self.jobs
        known = [j.size for j in jobs if j.size]
        unknown = sum(1 for j in jobs if not j.size)
        total = sum(known) + (int(sum(known) / len(known)) * unknown if known else 0)
        return {
            'done_bytes': sum(j.done for j in jobs),
            'total_bytes': total,
            'exact': unknown == 0,
            'files_done': sum(1 for j in jobs if j.status == DONE),
            'files_failed': sum(1 for j in jobs if j.status == FAILED),
            'files_total': len(jobs),
            'connections': sum(j.conns for j in jobs),
        }

    # ------------------------------------------------------------------ run
    def _run(self):
        try:
            pending = self.jobs
            for round_no in range(FILE_ROUNDS):
                if round_no:
                    self.log(f"Retrying {len(pending)} failed part(s), attempt {round_no + 1} of {FILE_ROUNDS}.", 'warn')
                    if self.stop_event.wait(5 * round_no):
                        break
                with ThreadPoolExecutor(max_workers=self.parallel_files) as pool:
                    list(pool.map(self._download_file, pending))
                pending = [j for j in self.jobs if j.status == FAILED]
                if not pending or self.stop_event.is_set():
                    break
        finally:
            self.session.close()
            self.finished.set()

    def _download_file(self, job):
        if self.stop_event.is_set():
            if job.status != DONE:
                job.status = STOPPED
            return
        try:
            job.error = ''
            if os.path.exists(job.path) and not os.path.exists(job.part_path) and os.path.getsize(job.path) > 0:
                job.size = job.done = os.path.getsize(job.path)     # finished in an earlier session
                job.status = DONE
                return

            job.status = RESOLVING
            size, ranged = self._probe(job)
            job.size = size
            job.status = DOWNLOADING
            if ranged and size:
                self._download_ranged(job)
            else:
                self._download_stream(job)
            job.status = DONE
            self.log(f"Finished {job.name}", 'ok')
        except _Stopped:
            job.status = STOPPED
        except Exception as exc:
            if self.stop_event.is_set():
                job.status = STOPPED
                return
            job.status = FAILED
            job.error = str(exc) or exc.__class__.__name__
            self.log(f"{job.name}: {job.error}", 'err')

    # ------------------------------------------------------------- requests
    def _headers(self, url, byte_range=None):
        h = {'User-Agent': HEADERS['User-Agent'], 'Accept': '*/*', 'Accept-Encoding': 'identity',
             'Referer': referer_for(url)}
        if byte_range:
            h['Range'] = byte_range
        return h

    def _get(self, url, byte_range=None):
        r = self.session.get(url, headers=self._headers(url, byte_range), stream=True, timeout=TIMEOUT)
        with self._resp_lock:
            self._responses.add(r)
        return r

    def _close(self, r):
        with self._resp_lock:
            self._responses.discard(r)
        try:
            r.close()
        except Exception:
            pass

    def _resolve(self, job, stale=None):
        """Direct URL for the job. `stale` is a URL that just failed: fetch a fresh one, but only once
        even if several connections report the same dead link at the same time."""
        with job.url_lock:
            if job.url and job.url != stale:
                return job.url
            try:
                url = self.resolver(job.item)
            except Exception as exc:
                raise Fatal(str(exc) or "could not get a download link")
            if not url:
                raise Fatal("could not get a download link")
            if stale:
                self.log(f"Refreshed the link for {job.name}.")
            job.url = url
            return url

    def _probe(self, job):
        """Ask for the first bytes. Returns (size or None, supports_ranges)."""
        last = "no answer from the host"
        for attempt in range(5):
            if attempt and self.stop_event.wait(min(20, 2 ** attempt)):
                raise _Stopped()
            if self.stop_event.is_set():
                raise _Stopped()
            url = self._resolve(job)
            r = None
            try:
                r = self._get(url, 'bytes=0-15')
                if r.status_code in EXPIRED:
                    last = f"host answered HTTP {r.status_code}"
                    self._resolve(job, stale=url)
                    continue
                if r.status_code not in (200, 206):
                    last = f"host answered HTTP {r.status_code}"
                    continue
                head = r.raw.read(16)
                if 'text/html' in r.headers.get('Content-Type', '').lower():
                    raise Fatal("the host sent a web page instead of the file")
                self._adopt_server_name(job, r)
                check_signature(job.name, head)
                if r.status_code == 206:
                    m = re.search(r'/(\d+)\s*$', r.headers.get('Content-Range', ''))
                    if m:
                        return int(m.group(1)), True
                    last = "host sent a broken Content-Range"
                    continue
                length = r.headers.get('Content-Length')
                return (int(length) if length and length.isdigit() else None), False
            except requests.RequestException as exc:
                last = f"connection problem ({exc.__class__.__name__})"
            finally:
                if r is not None:
                    self._close(r)
        raise Fatal(last)

    def _adopt_server_name(self, job, r):
        """Use the server's file name when the link itself did not carry a usable one."""
        if re.search(r'\.[A-Za-z0-9]{2,4}$', job.name) and job.name != 'fitgirl_part.bin':
            return
        m = re.search(r'filename\*?=(?:UTF-8\'\')?"?([^";]+)"?', r.headers.get('Content-Disposition', ''), re.I)
        if not m:
            return
        name = re.sub(r'[<>:"/\\|?*]', '_', requests.utils.unquote(m.group(1))).strip()
        if name:
            job.name = job.item['filename'] = name
            job.path = os.path.join(self.dest_dir, name)
            job.part_path, job.state_path = job.path + '.part', job.path + '.part.json'

    # ------------------------------------------------------- ranged download
    def _load_state(self, job):
        try:
            with open(job.state_path, 'r', encoding='utf-8') as f:
                state = json.load(f)
            if state.get('size') != job.size or os.path.getsize(job.part_path) != job.size:
                return None
            segs = [Segment(s, e, p) for s, e, p in state['segments'] if 0 <= s <= p <= e <= job.size]
            covered = sorted((s.start, s.end) for s in segs)
            pos = 0
            for start, end in covered:              # must tile the file exactly
                if start != pos:
                    return None
                pos = end
            return segs if pos == job.size else None
        except (OSError, ValueError, KeyError, TypeError):
            return None

    def _save_state(self, job):
        with job.lock:
            data = {'size': job.size, 'segments': [[s.start, s.end, s.pos] for s in job.segments]}
        tmp = job.state_path + '.tmp'
        try:
            with open(tmp, 'w', encoding='utf-8') as f:
                json.dump(data, f)
            os.replace(tmp, job.state_path)
        except OSError:
            pass

    def _download_ranged(self, job):
        segs = self._load_state(job)
        if segs is None:
            free = shutil.disk_usage(self.dest_dir).free
            if free < job.size + 64 * 1024 * 1024:
                raise Fatal(f"not enough free disk space for {job.name}")
            with open(job.part_path, 'wb') as f:
                f.truncate(job.size)
            n = max(1, min(self.connections, job.size // MIN_SPLIT or 1))
            step = job.size // n
            segs = [Segment(i * step, job.size if i == n - 1 else (i + 1) * step) for i in range(n)]
        else:
            self.log(f"Resuming {job.name}.")
        job.segments = segs
        job.done = sum(s.pos - s.start for s in segs)
        job.last_error = ''
        job.fatal = False
        self._save_state(job)

        workers = [threading.Thread(target=self._worker, args=(job,), daemon=True)
                   for _ in range(self.connections)]
        for w in workers:
            w.start()
        saved = time.time()
        while any(w.is_alive() for w in workers):
            time.sleep(0.2)
            if time.time() - saved >= SAVE_EVERY:
                self._save_state(job)
                saved = time.time()
        self._save_state(job)

        if all(s.left <= 0 for s in job.segments):
            os.replace(job.part_path, job.path)
            try:
                os.remove(job.state_path)
            except OSError:
                pass
            return
        if self.stop_event.is_set():
            raise _Stopped()
        raise Fatal(job.last_error or "the download kept failing")

    def _take(self, job):
        """Next range for an idle connection: an unowned one, else half of the largest busy one."""
        with job.lock:
            free = [s for s in job.segments if not s.owned and s.left > 0]
            if free:
                seg = max(free, key=lambda s: s.left)
                seg.owned = True
                return seg
            busy = [s for s in job.segments if s.owned and s.left >= 2 * MIN_SPLIT]
            if not busy:
                return None
            victim = max(busy, key=lambda s: s.left)
            mid = victim.pos + victim.left // 2
            seg = Segment(mid, victim.end)
            victim.end = mid
            seg.owned = True
            job.segments.append(seg)
            return seg

    def _worker(self, job):
        failures = 0
        try:
            fh = open(job.part_path, 'r+b', buffering=0)
        except OSError as exc:
            job.last_error = str(exc)
            return
        with fh:
            while not self.stop_event.is_set() and not job.fatal:
                seg = self._take(job)
                if seg is None:
                    return
                job.conns += 1
                try:
                    self._fetch_segment(job, seg, fh)
                    failures = 0
                except Fatal as exc:
                    job.last_error = str(exc)
                    job.fatal = True        # no point letting the other connections carry on
                    return
                except Exception as exc:
                    if self.stop_event.is_set():
                        return
                    failures += 1
                    job.last_error = str(exc) if isinstance(exc, Retry) else f"connection problem ({exc.__class__.__name__})"
                    if failures >= WORKER_TRIES:
                        return
                    self.stop_event.wait(min(20, 1.5 ** failures))
                finally:
                    job.conns -= 1
                    with job.lock:
                        seg.owned = False

    def _fetch_segment(self, job, seg, fh):
        url = self._resolve(job)
        start = seg.pos
        r = self._get(url, f'bytes={start}-{seg.end - 1}')
        try:
            if r.status_code in EXPIRED:
                self._resolve(job, stale=url)
                raise Retry(f"link expired (HTTP {r.status_code})")
            if r.status_code != 206:
                raise Retry(f"host answered HTTP {r.status_code}")
            m = re.match(r'bytes\s+(\d+)-', r.headers.get('Content-Range', ''))
            if not m or int(m.group(1)) != start:
                raise Retry("host sent the wrong byte range")
            if 'text/html' in r.headers.get('Content-Type', '').lower():
                self._resolve(job, stale=url)
                raise Retry("host sent a web page instead of the file")
            first = True
            for chunk in r.iter_content(CHUNK):
                if self.stop_event.is_set() or job.fatal:
                    return
                if first:
                    first = False
                    if start == 0:
                        check_signature(job.name, chunk[:16])
                with job.lock:
                    allowed = seg.end - seg.pos        # shrinks if another connection took the tail
                    if allowed <= 0:
                        return
                    data = chunk[:allowed]
                    fh.seek(seg.pos)
                    fh.write(data)
                    seg.pos += len(data)
                    job.done += len(data)
                    if seg.pos >= seg.end:
                        return
            if seg.left > 0:
                raise Retry("connection closed early")
        finally:
            self._close(r)

    # ------------------------------------------------ single-stream fallback
    def _download_stream(self, job):
        """For hosts without range support: one connection, restart from zero on failure."""
        last = ''
        for attempt in range(4):
            if attempt and self.stop_event.wait(min(20, 2 ** attempt)):
                raise _Stopped()
            url = self._resolve(job)
            job.done = 0
            r = None
            try:
                r = self._get(url)
                if r.status_code in EXPIRED:
                    self._resolve(job, stale=url)
                    last = f"link expired (HTTP {r.status_code})"
                    continue
                if r.status_code != 200:
                    last = f"host answered HTTP {r.status_code}"
                    continue
                job.conns = 1
                first = True
                with open(job.part_path, 'wb') as f:
                    for chunk in r.iter_content(CHUNK):
                        if self.stop_event.is_set():
                            raise _Stopped()
                        if first:
                            first = False
                            check_signature(job.name, chunk[:16])
                        f.write(chunk)
                        job.done += len(chunk)
                if job.size and job.done != job.size:
                    last = "connection closed early"
                    continue
                job.size = job.done
                os.replace(job.part_path, job.path)
                return
            except requests.RequestException as exc:
                if self.stop_event.is_set():
                    raise _Stopped()
                last = f"connection problem ({exc.__class__.__name__})"
            finally:
                job.conns = 0
                if r is not None:
                    self._close(r)
        raise Fatal(last or "the download kept failing")
