"""Engine tests against a local HTTP server: python -m unittest discover tests"""
import hashlib
import os
import sys
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import downloader
from downloader import DownloadEngine, DONE, FAILED

downloader.MIN_SPLIT = 64 * 1024
downloader.CHUNK = 16 * 1024

PAYLOAD = b'Rar!\x1a\x07\x01\x00' + os.urandom(3 * 1024 * 1024)


class Server:
    """Range-capable file server with switches for the failure modes real hosts show."""

    def __init__(self):
        self.ranges = True
        self.delay = 0.0            # seconds per 16 KB, to keep transfers observable
        self.drop_after = None      # close each connection after this many bytes
        self.valid_token = 'a'      # links with another token answer 403 (expired)
        self.html = False           # serve an ads page instead of the file
        self.hits = 0
        outer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = 'HTTP/1.1'

            def log_message(self, *a):
                pass

            def do_GET(self):
                outer.hits += 1
                if outer.html:
                    body = b'<!DOCTYPE html><html><body>Click here to download!</body></html>'
                    self.send_response(200)
                    self.send_header('Content-Type', 'text/html')
                    self.send_header('Content-Length', str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                if self.path.split('/')[1] != outer.valid_token:
                    self.send_response(403)
                    self.send_header('Content-Length', '0')
                    self.end_headers()
                    return
                rng = self.headers.get('Range')
                start, end = 0, len(PAYLOAD) - 1
                if rng and outer.ranges:
                    a, b = rng.split('=')[1].split('-')
                    start, end = int(a), min(int(b) if b else end, end)
                    self.send_response(206)
                    self.send_header('Content-Range', f'bytes {start}-{end}/{len(PAYLOAD)}')
                else:
                    self.send_response(200)
                self.send_header('Content-Type', 'application/octet-stream')
                self.send_header('Content-Length', str(end - start + 1))
                self.end_headers()
                sent = 0
                try:
                    for off in range(start, end + 1, 16384):
                        if outer.drop_after is not None and sent >= outer.drop_after:
                            self.close_connection = True
                            self.connection.close()
                            return
                        block = PAYLOAD[off:min(off + 16384, end + 1)]
                        self.wfile.write(block)
                        sent += len(block)
                        if outer.delay:
                            time.sleep(outer.delay)
                except OSError:
                    self.close_connection = True

        self.httpd = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.httpd.daemon_threads = True
        self.httpd.handle_error = lambda *a: None      # clients dropping connections is expected
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def url(self, token='a', name='game.part1.rar'):
        return f'http://127.0.0.1:{self.httpd.server_address[1]}/{token}/{name}'


def sha(path):
    with open(path, 'rb') as f:
        return hashlib.sha256(f.read()).hexdigest()


class EngineTests(unittest.TestCase):
    def setUp(self):
        self.srv = Server()
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        self.want = hashlib.sha256(PAYLOAD).hexdigest()

    def tearDown(self):
        self.srv.httpd.shutdown()
        self.srv.httpd.server_close()
        self.tmp.cleanup()

    def engine(self, items, resolver=None, **kw):
        return DownloadEngine(items, self.dir, resolver or (lambda it: it['direct']), **kw)

    def item(self, name='game.part1.rar', token='a'):
        return {'filename': name, 'direct': self.srv.url(token, name), 'original': 'page'}

    def run_engine(self, eng, timeout=90):
        eng.start()
        self.assertTrue(eng.wait(timeout), "engine did not finish")

    def test_multi_connection_download_is_byte_exact(self):
        items = [self.item(f'game.part{i}.rar') for i in range(1, 4)]
        eng = self.engine(items, connections=8, parallel_files=2)
        self.run_engine(eng)
        self.assertTrue(eng.ok, [j.error for j in eng.jobs])
        for it in items:
            path = os.path.join(self.dir, it['filename'])
            self.assertEqual(sha(path), self.want)
            self.assertFalse(os.path.exists(path + '.part'))
            self.assertFalse(os.path.exists(path + '.part.json'))
        self.assertGreater(self.srv.hits, 3 + 3 * 4)        # really used several connections

    def test_stop_then_resume_keeps_downloaded_bytes(self):
        self.srv.delay = 0.01
        eng = self.engine([self.item()], connections=4)
        eng.start()
        while eng.jobs[0].done < 400 * 1024:
            time.sleep(0.02)
        eng.stop()
        self.assertTrue(eng.wait(20))
        path = os.path.join(self.dir, 'game.part1.rar')
        self.assertTrue(os.path.exists(path + '.part.json'))
        self.assertFalse(os.path.exists(path))
        kept = eng.jobs[0].done
        self.assertGreater(kept, 0)

        self.srv.delay = 0
        eng2 = self.engine([self.item()], connections=4)
        eng2.start()
        deadline = time.time() + 5
        while not eng2.jobs[0].segments and time.time() < deadline:
            time.sleep(0.005)
        self.assertTrue(eng2.wait(60))
        self.assertTrue(eng2.ok, eng2.jobs[0].error)
        self.assertEqual(sha(path), self.want)

    def test_resume_does_not_refetch_finished_ranges(self):
        self.srv.delay = 0.01
        eng = self.engine([self.item()], connections=4)
        eng.start()
        while eng.jobs[0].done < 1024 * 1024:
            time.sleep(0.02)
        eng.stop()
        self.assertTrue(eng.wait(20))
        kept = eng.jobs[0].done

        self.srv.delay = 0
        eng2 = self.engine([self.item()], connections=4)
        seen = []
        orig_load = eng2._load_state
        eng2._load_state = lambda job: seen.append(sum(s.pos - s.start for s in (orig_load(job) or []))) or orig_load(job)
        self.run_engine(eng2)
        self.assertTrue(eng2.ok, eng2.jobs[0].error)
        self.assertEqual(seen[0], kept)

    def test_dropped_connections_are_retried(self):
        self.srv.drop_after = 200 * 1024
        eng = self.engine([self.item()], connections=4)
        self.run_engine(eng)
        self.assertTrue(eng.ok, eng.jobs[0].error)
        self.assertEqual(sha(os.path.join(self.dir, 'game.part1.rar')), self.want)

    def test_expired_link_is_refreshed(self):
        calls = []

        def resolver(it):
            calls.append(1)
            return self.srv.url('a', it['filename'])

        it = self.item(token='old')          # stale link answers 403
        eng = self.engine([it], resolver=resolver, connections=4)
        self.run_engine(eng)
        self.assertTrue(eng.ok, eng.jobs[0].error)
        self.assertEqual(len(calls), 1)
        self.assertEqual(sha(os.path.join(self.dir, 'game.part1.rar')), self.want)

    def test_html_page_is_rejected_not_saved(self):
        self.srv.html = True
        old, downloader.FILE_ROUNDS = downloader.FILE_ROUNDS, 1
        try:
            eng = self.engine([self.item()])
            self.run_engine(eng)
        finally:
            downloader.FILE_ROUNDS = old
        self.assertEqual(eng.jobs[0].status, FAILED)
        self.assertIn('web page', eng.jobs[0].error)
        self.assertEqual(os.listdir(self.dir), [])

    def test_host_without_ranges_falls_back_to_single_stream(self):
        self.srv.ranges = False
        eng = self.engine([self.item()])
        self.run_engine(eng)
        self.assertTrue(eng.ok, eng.jobs[0].error)
        self.assertEqual(sha(os.path.join(self.dir, 'game.part1.rar')), self.want)

    def test_finished_file_is_not_downloaded_again(self):
        self.run_engine(self.engine([self.item()]))
        hits = self.srv.hits
        eng = self.engine([self.item()])
        self.run_engine(eng)
        self.assertEqual(eng.jobs[0].status, DONE)
        self.assertEqual(self.srv.hits, hits)


if __name__ == '__main__':
    unittest.main()
