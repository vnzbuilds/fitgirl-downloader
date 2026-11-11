"""
Unpacks downloaded repack archives with 7-Zip.

The installer ships 7z.exe + 7z.dll next to the app (folder "7zip"), so nothing else has to be
installed. When running from source, an installed 7-Zip or WinRAR is used instead.
"""
import glob
import os
import re
import subprocess
import sys

ARCHIVE_GLOBS = ("*.rar", "*.zip", "*.7z")
PART_RE = re.compile(r'^(.*?)(?:\.part(\d+))?\.(rar|zip|7z)$', re.IGNORECASE)


def resource_path(rel):
    base = getattr(sys, '_MEIPASS', os.path.dirname(os.path.abspath(__file__)))
    return os.path.join(base, rel)


class ArchiveExtractor:
    def __init__(self):
        self.tool_type, self.tool_path = self.find_extraction_tool()
        self._proc = None
        self.cancelled = False

    @staticmethod
    def find_extraction_tool():
        candidates = [
            ('7z', resource_path(os.path.join('7zip', '7z.exe'))),
            ('7z', os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])), '7zip', '7z.exe')),
        ]
        for env in ('ProgramFiles', 'ProgramFiles(x86)', 'ProgramW6432'):
            root = os.environ.get(env)
            if root:
                candidates.append(('7z', os.path.join(root, '7-Zip', '7z.exe')))
        try:
            import winreg
            for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
                try:
                    with winreg.OpenKey(hive, r"SOFTWARE\7-Zip") as key:
                        candidates.append(('7z', os.path.join(winreg.QueryValueEx(key, "Path")[0], '7z.exe')))
                except OSError:
                    pass
        except ImportError:
            pass
        for env in ('ProgramFiles', 'ProgramFiles(x86)'):
            root = os.environ.get(env)
            if root:
                candidates.append(('winrar', os.path.join(root, 'WinRAR', 'UnRAR.exe')))
                candidates.append(('winrar', os.path.join(root, 'WinRAR', 'WinRAR.exe')))
        for kind, path in candidates:
            if os.path.isfile(path):
                return kind, path
        return None, None

    # ------------------------------------------------------------- discovery
    @staticmethod
    def archive_sets(folder):
        """
        Groups the archives in `folder` into sets. Returns [(first_part_path, [all part paths])],
        so "game.part01.rar ... part20.rar" is one set and a lone "extras.rar" is another.
        """
        groups = {}
        for pattern in ARCHIVE_GLOBS:
            for path in glob.glob(os.path.join(folder, pattern)):
                m = PART_RE.match(os.path.basename(path))
                if not m:
                    continue
                key = (m.group(1).lower(), m.group(3).lower())
                groups.setdefault(key, []).append((int(m.group(2)) if m.group(2) else 1, path))
        sets = []
        for parts in groups.values():
            parts.sort()
            sets.append((parts[0][1], [p for _, p in parts]))
        return sorted(sets)

    # ------------------------------------------------------------ extraction
    def extract(self, folder, extract_to=None, delete_after=False, on_progress=None, log=None):
        """
        Extracts every archive set in `folder`. on_progress(percent, text) is called as 7-Zip reports.
        Archives are deleted only after ALL sets extracted cleanly. Returns (ok, message).
        """
        log = log or (lambda msg, level='info': None)
        if not self.tool_path:
            return False, "7-Zip was not found. Install 7-Zip (7-zip.org) or use the installer build, which includes it."
        sets = self.archive_sets(folder)
        if not sets:
            return False, "No archives to extract in this folder."
        extract_to = extract_to or folder
        os.makedirs(extract_to, exist_ok=True)
        self.cancelled = False

        for idx, (starter, _) in enumerate(sets, 1):
            name = os.path.basename(starter)
            log(f"Extracting {name} ({idx} of {len(sets)}).")
            if self.tool_type == '7z':
                cmd = [self.tool_path, "x", starter, f"-o{extract_to}", "-y", "-bsp1", "-bso0"]
            else:
                cmd = [self.tool_path, "x", "-o+", "-y", starter, extract_to + "\\"]
            code, tail = self._run(cmd, lambda pct, text: on_progress and on_progress(
                (idx - 1 + pct / 100) / len(sets) * 100, f"{name}: {text}" if text else name))
            if self.cancelled:
                return False, "Extraction cancelled."
            if code != 0:
                detail = tail.strip().splitlines()[-1] if tail.strip() else f"exit code {code}"
                return False, f"Could not extract {name}: {detail}"

        if delete_after:
            freed = 0
            for _, parts in sets:
                for path in parts:
                    try:
                        size = os.path.getsize(path)
                        os.remove(path)
                        freed += size
                    except OSError as exc:
                        log(f"Could not delete {os.path.basename(path)}: {exc}", 'warn')
            log(f"Deleted the archives, freed {freed / 1024 ** 3:.2f} GB.")
        return True, f"Extracted {len(sets)} archive set(s)."

    def cancel(self):
        self.cancelled = True
        proc = self._proc
        if proc and proc.poll() is None:
            try:
                proc.kill()
            except OSError:
                pass

    def _run(self, cmd, on_progress):
        flags = subprocess.CREATE_NO_WINDOW if sys.platform == "win32" else 0
        try:
            proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                    stdin=subprocess.DEVNULL, creationflags=flags)
        except OSError as exc:
            return 1, str(exc)
        self._proc = proc
        tail, buf = '', b''
        while True:
            block = proc.stdout.read(256)       # 7-Zip redraws progress with \r and backspaces
            if not block:
                break
            buf += block
            pieces = re.split(rb'[\r\n\x08]+', buf)
            buf = pieces.pop()
            for raw in pieces:
                line = raw.decode('utf-8', 'replace').strip()
                if not line:
                    continue
                m = re.match(r'(\d{1,3})%(?:\s+\d+)?(?:\s+-\s+(.*))?', line)
                if m:
                    on_progress(min(100, int(m.group(1))), (m.group(2) or '').strip())
                else:
                    tail = (tail + '\n' + line)[-2000:]
        proc.wait()
        self._proc = None
        return proc.returncode, tail
