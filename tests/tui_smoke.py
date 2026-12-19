"""Optional real-terminal test: python3 tests/tui_smoke.py (requires tmux)."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess as sp
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith(('/search/v2/paper/discover/embedding?', '/search/v2/paper/discover/keyword?')):
            body = json.dumps([{'paperId': '2401.12345', 'title': 'Fixture search result'}])
        elif self.path == '/overview/2401.12345.md':
            body = '# Fixture search result\n\nShort abstract only.'
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.end_headers()
        self.wfile.write(body.encode())

    def log_message(self, *_):
        pass


def run(root, url):
    exe = Path(__file__).resolve().parents[1] / 'bin/paperlit'
    env = dict(os.environ, PAPERLIT_DATA=str(root), XDG_CONFIG_HOME=str(root),
               ALPHAXIV_WEB_URL=url, ALPHAXIV_API_URL=url, PAPERLIT_CURL='false',
               PAPERLIT_GRAB_DIR=str(root/'grab'), PATH=f'{root}:{os.environ["PATH"]}')
    env.pop('TMUX', None)
    sp.run([exe, 'init'], env=env, check=True)
    sp.run([exe, 'group', 'add', 'Testing', '--description', 'isolated'], env=env, check=True)
    paths = [root / f'a ; {{id}} 你好.{ext}' for ext in ('pdf', 'md')]
    with sqlite3.connect(root/'catalog.db') as db:
        db.execute("INSERT INTO works(work_id,kind,title,title_norm,year,created_at,updated_at) VALUES ('test1','paper','Sample Paper','sample paper',2025,1,1)")
        for file in paths:
            file.write_text('fixture')
            role = file.suffix[1:]
            db.execute("INSERT INTO files(file_id,work_id,role,path,sha256,bytes,added_at) VALUES (?, 'test1', ?, ?, 'fixture',7,1)", (role,role,str(file)))
    cfg = root/'paperlit/config.toml'
    cfg.parent.mkdir()
    cfg.write_text('[[custom]]\nkey="x"\nlabel="Log"\nargs=["open", "{id}", "{title}", "{path}"]\n')
    sp.run([exe, 'remote', '--default', 'keyword,embedding'], env=env, check=True)
    (root/'open').write_text('#!/bin/sh\nprintf "%s\\n" "$@" >> "$PAPERLIT_DATA/log"\n')
    (root/'open').chmod(0o755)

    def tmux(*args, check=True):
        return sp.run(['tmux', '-S', str(root/'sock'), '-f', '/dev/null', *args],
                      env=env, text=True, capture_output=True, check=check, timeout=4).stdout

    def expect(needle, *keys):
        if keys:
            tmux('send-keys', *keys)
        for _ in range(80):
            screen = tmux('capture-pane', '-p')
            if needle in screen:
                return screen
            time.sleep(0.04)
        raise AssertionError(f'Expected {needle!r} in:\n{screen}')

    try:
        tmux('new-session', '-d', '-x', '115', '-y', '22', str(exe), 'tui')
        print(expect('Sample Paper'))
        expect('Log', '?')
        expect('已执行 open', '?', 'p')
        expect('加入或移出', 'a')
        expect('已加入 Testing', 'Enter')
        expect('已执行 open', 'm')
        expect('本地精确搜索', '/')
        expect('精确 · test1', 'test1', 'Enter')
        expect('已执行 open', 'x')
        expect('keyword,embedding', 'r')
        screen = expect('Fixture search result', 'demo', 'Enter')
        assert '1 条结果' in screen and 'keyword:' in screen and 'embedding:' in screen, screen
        expect('远端 · keyword ·', 'r', 'Tab')
        expect('远端 · embedding ·', 'Tab')
        # Wait for completion, not the identical title left over from the first query.
        print(expect('embedding · second', 'second', 'Enter'))
        expect('report.md', 'g')
        expect('已执行 open', 'Enter')
        log = (root/'log').read_text().splitlines()
        assert log == [*map(str,paths),'test1','Sample Paper',str(paths[0]),str(root/'grab/alphaxiv/2401.12345/report.md')], log
        tmux('resize-window','-x','54','-y','14')
        expect('Sample Paper', 'Escape')
        tmux('send-keys', 'q')
        for _ in range(40):
            if not tmux('list-sessions',check=False):
                break
            time.sleep(0.04)
        else:
            raise AssertionError('q did not exit')
    finally:
        tmux('kill-server',check=False)  # only this test's isolated socket


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(('127.0.0.1',0), Fixture) as server:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            run(Path(temp), f'http://127.0.0.1:{server.server_port}')
        finally:
            server.shutdown()
