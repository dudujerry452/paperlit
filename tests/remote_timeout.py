"""Offline wall-clock test: python3 tests/remote_timeout.py (runs in ~30s)."""
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time


class Fixture(BaseHTTPRequestHandler):
    closed = {s: threading.Event() for s in ('keyword', 'all')}

    def do_GET(self):
        if self.path.startswith('/search/'):
            self.connection.settimeout(35)
            if self.connection.recv(1) == b'':
                source = 'keyword' if 'test-keyword' in self.path else 'all'
                self.closed[source].set()
            return
        if self.path.startswith('/works?'):
            body = {'results': [{'id': 'https://openalex.org/W123', 'title': 'Fast hit'}]}
        elif self.path.startswith('/esearch.fcgi?'):
            body = {'esearchresult': {'idlist': []}}
        else:
            return self.send_error(404)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def log_message(self, *_):
        pass


def run(root, url):
    exe = Path(__file__).resolve().parents[1] / 'bin/paperlit'
    helper = root / 'slow-cnki'
    helper.write_text('#!/bin/sh\nsleep 60 &\necho "$!" > "$PAPERLIT_DATA/$4"\nwait\n')
    helper.chmod(0o755)
    env = dict(os.environ, PAPERLIT_DATA=str(root), PAPERLIT_CNKI_PYTHON=str(helper),
               ALPHAXIV_API_URL=url, OPENALEX_API_URL=url, PUBMED_API_URL=url)

    def check(source):
        start = time.monotonic()
        proc = subprocess.run([exe, 'remote', '--source', source, f'test-{source}', '--json'],
                              env=env, capture_output=True, text=True, timeout=36)
        elapsed = time.monotonic() - start
        seconds = 15 if source == 'keyword' else 30
        assert seconds <= elapsed < seconds + 5, (source, elapsed, proc.stderr)
        if source != 'cnki':
            assert 'keyword: timeout after 15s' in proc.stderr, proc.stderr
            assert Fixture.closed[source].wait(1), 'search socket still open'
        if source != 'keyword':
            assert 'cnki: timeout after 30s' in proc.stderr, proc.stderr
            pid = int((root / f'test-{source}').read_text())
            for _ in range(50):
                if not Path(f'/proc/{pid}').exists():
                    break
                time.sleep(.02)
            else:
                raise AssertionError(f'CNKI descendant {pid} survived')
        if source == 'all':
            assert proc.returncode == 0 and json.loads(proc.stdout)[0]['title'] == 'Fast hit'
        else:
            assert proc.returncode == 5, proc
        print(f'{source}: {elapsed:.2f}s, exit {proc.returncode}')

    with ThreadPoolExecutor(3) as pool:
        list(pool.map(check, ['keyword', 'cnki', 'all']))


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(('127.0.0.1', 0), Fixture) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run(Path(temp), f'http://127.0.0.1:{server.server_port}')
        finally:
            server.shutdown()
