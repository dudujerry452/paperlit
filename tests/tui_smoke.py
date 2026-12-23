"""Optional real-terminal test: python3 tests/tui_smoke.py (requires tmux)."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess as sp
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Fixture(BaseHTTPRequestHandler):
    lookups = []
    pending = {s: threading.Event() for s in ('keyword', 'embedding')}
    cancelled = {s: threading.Event() for s in pending}

    def do_GET(self):
        if self.path.startswith('/overview/'):
            self.lookups.append(self.path)
        if 'q=stall' in self.path:
            source = self.path.split('?')[0].split('/')[-1]
            self.pending[source].set()
            self.connection.settimeout(5)
            if self.connection.recv(1) == b'':
                self.cancelled[source].set()
            return
        if self.path.startswith(('/search/v2/paper/discover/embedding?', '/search/v2/paper/discover/keyword?')):
            body = json.dumps([{'paperId': '2401.12345', 'title': 'Fixture search result'}])
        elif self.path == '/overview/2401.45678.md':
            body = '# Temporary cache item\n\nArchive me.'
        elif self.path == '/overview/2401.54321.md':
            body = '# Fresh mountain geometry\n\nShort abstract.'
        elif self.path == '/overview/2401.67890.md':
            body = '# Favorite snow study\n\nAnother short abstract.'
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
    exe = os.environ.get('PAPERLIT_TEST_BIN') or Path(__file__).resolve().parents[1] / 'bin/paperlit'
    env = dict(os.environ, PAPERLIT_DATA=str(root), XDG_CONFIG_HOME=str(root),
               PAPERLIT_CNKI_PYTHON=str(root/'cnki'),
               ALPHAXIV_WEB_URL=url, ALPHAXIV_API_URL=url, PAPERLIT_CURL='false',
               PAPERLIT_GRAB_DIR=str(root/'grab'), PATH=f'{root}:{os.environ["PATH"]}')
    env.pop('TMUX', None)
    for key in ('PAPERLIT_SYSTEM_CONFIG', 'PAPERLIT_CHROME_PATH', 'PAPERLIT_REMOTE_SOURCE',
                'PAPERLIT_BROWSER_TIMEOUT', 'PAPERLIT_NO_BROWSER'):
        env.pop(key, None)
    helper = root/'convert.py'
    helper.write_text('print("## Page 1")\nprint("new full text " * 40)\n')
    env['PAPERLIT_PDF2MD'] = str(helper)
    env['PAPERLIT_PYTHON'] = sys.executable
    sp.run([exe, 'init'], env=env, check=True)
    sp.run([exe, 'group', 'add', 'Testing', '--description', 'isolated'], env=env, check=True)
    paths = [root / f'a ; {{id}} 你好.{ext}' for ext in ('pdf', 'md')]
    with sqlite3.connect(root/'catalog.db') as db:
        db.execute("INSERT INTO works(work_id,kind,title,title_norm,year,created_at,updated_at) VALUES ('test1','paper','Sample Paper','sample paper',2025,1,1)")
        db.execute("INSERT INTO tags VALUES ('test1', 'unrelated')")
        for file in paths:
            file.write_text('fixture')
            role = file.suffix[1:]
            db.execute("INSERT INTO files(file_id,work_id,role,path,sha256,bytes,added_at) VALUES (?, 'test1', ?, ?, 'fixture',7,1)", (role,role,str(file)))
    cfg = root/'paperlit/settings.toml'
    cfg.parent.mkdir()
    defaults = root/'hm-defaults'
    hm_text = ('browser_timeout = 77\npdf=["xdg-open","{path}"]\n'
               '[[custom]]\nkey="v"\nlabel="Log"\nargs=["open", "{id}", "{title}", "{path}"]\n')
    defaults.write_text(hm_text)
    hm = cfg.with_name('config.toml')
    hm.symlink_to(defaults)
    sp.run([exe, 'remote', '--default', 'keyword,embedding'], env=env, check=True)
    (root/'open').write_text('#!/bin/sh\nprintf "%s\\n" "$@" >> "$PAPERLIT_DATA/log"\n')
    (root/'open').chmod(0o755)
    (root/'cnki').write_text('#!/bin/sh\nsleep 8 &\necho "$!" > "$PAPERLIT_DATA/child"\nwait\n')
    (root/'cnki').chmod(0o755)
    # A slow, noisy viewer should neither own the terminal nor block the next key.
    (root/'xdg-open').write_text(f'#!{sys.executable}\n' + """
import os, sys, time
from pathlib import Path
root = Path(os.environ['PAPERLIT_DATA'])
assert all(os.readlink(f'/proc/self/fd/{fd}') == '/dev/null' for fd in range(3))
print('viewer stdout')
print('viewer stderr', file=sys.stderr)
with (root/'log').open('a') as f:
    print(sys.argv[1], file=f)
(root/'viewer').write_text(str(os.getpid()))
# Stay alive through the full suite, including slow debug builds.
deadline = time.monotonic() + 90
while root.is_dir() and time.monotonic() < deadline:
    if (root/'finished').exists():
        (root/'survived').touch()
        break
    time.sleep(.05)
""")
    (root/'xdg-open').chmod(0o755)

    def wait_for(condition):
        for _ in range(100):
            if condition():
                return
            time.sleep(.02)
        raise AssertionError(f'timed out: {condition}')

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
        # No file required. The work panel must not dispatch to groups or files.
        expect('新建本地文献', '2', 'n')
        expect('标题不能为空', 'Enter')
        expect('年份请填写四位数字', '独立笔记', 'Tab', '张三；李四', 'Tab', 'bad', 'Enter')
        screen = expect('已新建文献 · 独立笔记', 'DC', '2026', 'Enter')
        assert '暂无附件' in screen and '张三, 李四' in screen, screen
        note, = db.execute("SELECT work_id FROM works WHERE kind='note' AND year=2026").fetchone()
        expect('编辑文献', 'e')
        expect('已更新文献 · 独立小笔记', 'Home', 'Right', 'Right', '小', 'Enter')
        assert db.execute('SELECT title FROM works WHERE work_id=?', (note,)).fetchone() == ('独立小笔记',)
        expect('添加用户附件', '4', 'n')
        expect('已添加用户附件', str(paths[1]), 'Enter')
        saved = Path(db.execute('SELECT path FROM files WHERE work_id=?', (note,)).fetchone()[0])
        expect('删除本地文献？', '2', 'd')
        tmux('send-keys', 'Escape')
        wait_for(lambda: '删除本地文献？' not in tmux('capture-pane', '-p'))
        expect('编辑文献', 'e')
        tmux('send-keys', 'Escape')
        wait_for(lambda: '编辑文献' not in tmux('capture-pane', '-p'))
        screen = expect('已归档文献 · 独立小笔记', 'd', 'y')
        assert '1/1' in screen and saved.is_file() and paths[1].is_file(), screen
        assert db.execute('SELECT status FROM works WHERE work_id=?', (note,)).fetchone() == ('archived',)
        expect('论文（空格切换）', 'n', '测试论文', 'Tab', 'Tab', 'Tab', 'Space')
        expect('已新建文献 · 测试论文', 'Enter')
        expect('已归档文献 · 测试论文', 'd', 'y')

        # The settings screen is separate from the 1-4 panel screen; Nix defaults
        # and user overrides stay in separate TOML layers.
        expect('5 设置', '5')
        screen = expect('Chrome 路径')
        assert '浏览器验证超时' in screen and '77 秒' in screen and 'Nix 默认' in screen, screen
        expect('设置 · Chrome 路径', 'Enter')
        screen = expect('已保存设置 · Chrome 路径', '/bin/sh', 'Enter')
        assert '/bin/sh' in cfg.read_text(), cfg.read_text()
        expect('设置 · 浏览器验证超时', 'j', 'Enter')
        screen = expect('已保存设置 · 浏览器验证超时', 'DC', '42', 'Enter')
        assert '42 秒' in screen and '[用户]' in screen, screen
        cfg_text = cfg.read_text()
        assert 'browser_timeout = 42' in cfg_text and '[[custom]]' not in cfg_text, cfg_text
        expect('已保存设置 · 弹出浏览器验证：关闭', 'j', 'j', 'j', 'Enter')
        assert 'allow_browser = false' in cfg.read_text()
        expect('已保存设置 · 弹出浏览器验证：允许', 'Enter')
        assert 'allow_browser = true' in cfg.read_text()
        assert hm.is_symlink() and hm.read_text() == hm_text
        assert 'remote_source = "keyword,embedding"' in cfg.read_text()
        expect('Sample Paper', 'Escape')
        # A short remark is work metadata, not a note attachment or a search snippet.
        expect('文献备注 · test1', 'b')
        screen = expect('已保存备注', '复读3', 'Left', 'BSpace', '核', 'End', '页', 'Enter')
        assert '备注: 复核3页' in screen, screen
        expect('discard', 'b', 'DC', 'discard')
        tmux('send-keys', 'Escape')
        wait_for(lambda: '文献备注 · test1' not in tmux('capture-pane', '-p'))
        expect('备注: 复核3页')
        expect('备注: 复核第3页', 'b', 'Left', 'Left', '第', 'Enter')
        assert db.execute("SELECT value FROM meta WHERE key='remark:test1'").fetchone() == ('复核第3页',)
        assert db.execute("SELECT count(*) FROM files WHERE work_id='test1'").fetchone() == (2,)
        assert not db.execute("SELECT 1 FROM events WHERE detail_json LIKE '%复核%'").fetchone()
        # Another terminal editing the same remark must not be silently overwritten.
        expect('文献备注 · test1', 'b')
        with db:
            db.execute("UPDATE meta SET value='另一个终端' WHERE key='remark:test1'")
        expect('备注已变动', 'stale', 'Enter')
        tmux('send-keys', 'Escape')
        wait_for(lambda: '文献备注 · test1' not in tmux('capture-pane', '-p'))
        expect('备注: 另一个终端', 'R')
        expect('备注: 复核第3页', 'b', 'DC', '复核第3页', 'Enter')
        # P asks before replacing an existing PDF; cancelling leaves it intact.
        # P/M/U/D are inert in the work panels. c/b/a are inert in Files.
        expect('重新拉取 PDF？', 'P', '3', 'D', 'M', 'U', '4', 'c', 'b', 'a', 'P')
        assert db.execute("SELECT tag FROM tags").fetchall() == [('unrelated',)]
        tmux('send-keys', 'n')
        wait_for(lambda: '重新拉取 PDF？' not in tmux('capture-pane', '-p'))
        expect('错误 · 该文献没有远端来源', 'P', 'y')
        assert all(p.is_file() for p in paths)
        assert db.execute("SELECT count(*) FROM files WHERE work_id='test1' AND role='pdf'").fetchone() == (1,)
        # Library shortcuts only affect real groups. Test a rename across the sort
        # boundary, reuse of the old name and removal of the last membership.
        expect('内置文献库不能编辑或删除', '1', 'd')
        expect('新建分组', 'n')
        expect('说明不能为空', 'Alpha', 'Tab', 'Enter')
        expect('已新建分组 · Alpha', 'first', 'Enter')
        gid = db.execute("SELECT group_id FROM groups WHERE name='Alpha'").fetchone()[0]
        expect('Sample Paper', 'Home', 'Enter')
        expect('已加入 Alpha', 'a', 'Enter')
        expect('已加入精选', 'c')
        expect('编辑分组', '1', 'G', 'k', 'e')
        expect('already exists', 'DC', 'testing', 'Enter')
        screen = expect('已更新分组 · Zeta', 'DC', 'Zeta', 'Tab', 'DC', 'updated', 'Enter')
        assert '# Zeta (1)' in screen and '★ Sample Paper' in screen, screen
        assert db.execute("SELECT name,description FROM groups WHERE group_id=?", (gid,)).fetchone() == ('Zeta','updated')
        expect('已新建分组 · Alpha', 'n', 'Alpha', 'Tab', 'second', 'Enter')
        expect('已加入 Alpha', 'G', 'Enter', 'a', 'Enter')
        assert '保留文献和附件' in expect('删除分组？', '1', 'd')
        expect('Zeta (1)', 'Escape')
        assert db.execute("SELECT count(*) FROM groups").fetchone() == (3,)
        screen = expect('已删除分组 · Zeta', 'd', 'y')
        assert '# 未分组' in screen and '暂无未分组' in screen, screen
        assert db.execute("SELECT count(*) FROM work_groups WHERE work_id='test1'").fetchone() == (1,)
        expect('删除分组？', 'j', 'd')
        screen = expect('已删除分组 · Alpha', 'y')
        assert '★ Sample Paper' in screen and '分组: # 未分组' in screen, screen
        assert '备注: 复核第3页' in screen, screen
        assert db.execute("SELECT count(*) FROM work_groups").fetchone() == (0,)
        assert all(p.read_text() == 'fixture' for p in paths)
        expect('内置文献库不能编辑或删除', 'e')
        expect('已移出精选', 'Home', 'Enter', 'c')
        expect('暂无精选', '1', 'j', 'Enter')
        expect('Sample Paper', '1', 'k', 'Enter')
        assert '★ Sample Paper' in expect('已加入精选', 'c')
        expect('★ Sample Paper', '1', 'j', 'Enter')
        assert '暂无精选' in expect('已移出精选', 'c')
        expect('Sample Paper', '1', 'k', 'Enter')
        assert all(p.is_file() for p in paths)
        expect('Log', '?')
        expect('已执行 xdg-open', '?', 'p')
        wait_for(lambda: (root/'viewer').exists() and (root/'viewer').stat().st_size)
        viewer = int((root/'viewer').read_text())
        tui = int(tmux('display-message', '-p', '#{pane_pid}'))
        assert os.getsid(viewer) != os.getsid(tui)
        assert int(Path(f'/proc/{viewer}/stat').read_text().split()[3]) != tui
        expect('加入或移出', 'a')
        expect('已加入 Testing', 'Enter')
        expect('已执行 open', 'm')
        wait_for(lambda: len((root/'log').read_text().splitlines()) == 2)
        expect('本地精确搜索', '/')
        expect('精确 · test1', 'test1', 'Enter')
        expect('已加入精选', 'c')
        expect('已移出精选', 'c')
        expect('已执行 open', 'v', '4', 'v')
        expect('keyword,embedding', 'r')
        expect('正在搜索', 'stall', 'Enter')
        assert all(event.wait(2) for event in Fixture.pending.values())
        expect('已取消搜索', 'Escape')
        assert all(event.wait(2) for event in Fixture.cancelled.values())
        expect('远端 · cnki ·', 'r', *(['Tab'] * 6))
        expect('正在搜索', 'stall', 'Enter')
        wait_for(lambda: (root/'child').exists() and (root/'child').stat().st_size)
        descendant = int((root/'child').read_text())
        expect('已取消搜索', 'Escape')
        wait_for(lambda: not Path(f'/proc/{descendant}').exists())
        screen = expect('Fixture search result', 'r', 'demo', 'Enter')
        assert '1 条结果' in screen and 'keyword:' in screen and 'embedding:' in screen, screen
        expect('远端 · keyword ·', 'r', 'Tab')
        expect('远端 · embedding ·', 'Tab')
        # Wait for completion, not the identical title left over from the first query.
        print(expect('embedding · second', 'second', 'Enter'))
        expect('远端搜索结果不能直接编辑或删除', 'e')
        expect('请先按 g 缓存或按 i 入库，再写备注', 'b')
        expect('远端搜索结果不能直接编辑或删除', 'd')
        # g persists a cache row; it does not enter the local shelf or f.
        screen = expect('已存入远端缓存', 'g')
        assert 'remote-cache' in screen and '未入库' not in screen, screen
        assert 'd 删除缓存' in screen and 'e 编辑' not in screen, screen
        expect('远端缓存不能编辑', 'e')
        expect('删除远端缓存？', 'd')
        expect('备注: 待读', 'n', 'b', '待读', 'Enter')
        expect('已执行 open', 'Enter', 'Enter')
        wait_for(lambda: len((root/'log').read_text().splitlines()) == 6)
        log = (root/'log').read_text().splitlines()
        report = root/'remote/alphaxiv/2401.12345.md'
        assert log == [*map(str,paths),'test1','Sample Paper',str(paths[0]),str(report)], log
        assert report.is_file() and not (root/'grab').exists()
        origin = 'remote:alphaxiv:2401.12345'
        cached = db.execute("SELECT work_id FROM works WHERE origin=? AND status='remote-cache'", (origin,)).fetchone()[0]
        files = db.execute('SELECT file_id,path FROM files WHERE work_id=?', (cached,)).fetchall()
        assert files
        assert 'Fixture search result' not in expect('Sample Paper', 'Escape')
        expect('0 条结果', 'f', 'Fixture search result', 'Enter')
        expect('Sample Paper', 'Escape')
        expect('暂无未分组', '1', 'j', 'j', 'j', 'Enter')
        expect('Fixture search result', '1', 'k', 'Enter')
        expect('已加入精选', 'c')
        assert db.execute("SELECT status FROM works WHERE work_id=?", (cached,)).fetchone() == ('remote-cache',)

        # Deleting a group containing a cached work must not promote it.
        expect('已新建分组 · CacheOnly', '1', 'n', 'CacheOnly', 'Tab', 'temporary', 'Enter')
        expect('Fixture search result', 'Home', 'j', 'j', 'Enter')
        expect('已加入 CacheOnly', 'a', 'Enter')
        expect('删除分组？', '1', 'j', 'j', 'd')
        screen = expect('已删除分组 · CacheOnly', 'y')
        assert '暂无未分组' in screen and 'Fixture search result' not in screen, screen
        assert db.execute("SELECT status FROM works WHERE work_id=?", (cached,)).fetchone() == ('remote-cache',)
        expect('Fixture search result', 'k', 'Enter')

        # Converting a saved cache entry reuses its ID and files without another request.
        before = Fixture.lookups.copy()
        screen = expect('已入本地文献库 · 已精选', 'i')
        assert '0/0' in screen and Fixture.lookups == before, screen
        assert db.execute("SELECT work_id FROM works WHERE origin=? AND status='curated'", (origin,)).fetchone() == (cached,)
        assert db.execute('SELECT file_id,path FROM files WHERE work_id=?', (cached,)).fetchall() == files
        screen = expect('精确 · Fixture search result', 'f', 'Fixture search result', 'Enter')
        assert '1 条结果' in screen and '★ Fixture search result' in screen, screen
        assert '备注: 待读' in screen and '复核第3页' not in screen, screen
        expect('已移出精选', 'c')
        expect('0/0', 'Escape')

        # Ungrouped is a view, not a membership. Removing the last group restores it.
        screen = expect('Fixture search result', '1', 'j', 'Enter')
        assert '1/1' in screen and 'Sample Paper' not in screen, screen
        expect('暂无未分组', 'a', 'Enter')
        expect('Fixture search result', '1', 'j', 'Enter')
        expect('已移出 Testing', 'a', 'Enter')
        expect('Fixture search result', '1', 'k', 'Enter')
        assert db.execute('SELECT count(*) FROM groups').fetchone() == (1,)

        # Direct i and I both enter f immediately; only I adds a star.
        expect('Fresh mountain geometry', 'r', 'alphaxiv:2401.54321', 'Enter')
        screen = expect('已入本地文献库', 'i')
        assert '★' not in screen and '分组: # 未分组' in screen, screen
        assert '1 条结果' in expect('精确 · Fresh mountain', 'f', 'Fresh mountain', 'Enter')
        expect('Favorite snow study', 'r', 'alphaxiv:2401.67890', 'Enter')
        screen = expect('已入本地文献库 · 已精选', 'I')
        assert '★ Favorite snow study' in screen, screen
        assert '1 条结果' in expect('精确 · Favorite snow', 'f', 'Favorite snow', 'Enter')
        assert db.execute("SELECT count(*) FROM works WHERE status='curated'").fetchone() == (4,)
        assert sp.run([exe, 'find', 'Favorite snow study'], env=env, capture_output=True).returncode == 0
        expect('1/3', 'Escape')
        screen = expect('1/1', '1', 'k', 'k', 'Enter')
        assert '★ Favorite snow study' in screen, screen
        expect('暂无精选', 'c')
        assert db.execute('SELECT * FROM tags').fetchall() == [('test1', 'unrelated')]
        assert all(Path(p).is_file() for p, in db.execute('SELECT path FROM files'))
        expect('1/4', '1', 'k', 'Enter')
        expect('精确 · test1', 'f', 'test1', 'Enter')
        assert '备注: 复核第3页' in expect('已根据 PDF 重新生成 MD', '4', 'M')
        generated = Path(db.execute("SELECT path FROM files WHERE text_quality='regenerated'").fetchone()[0])
        assert 'new full text' in generated.read_text() and paths[1].read_text() == 'fixture'
        expect('已执行 open', 'm')
        wait_for(lambda: (root/'log').read_text().splitlines()[-1] == str(generated))
        assert '备注: 复核第3页' in expect('已恢复上个版本', 'U')
        assert '备注: ' not in expect('已清除备注', '3', 'b', 'DC', 'Enter')
        assert db.execute("SELECT key,value FROM meta WHERE key LIKE 'remark:%'").fetchall() == [('remark:' + cached, '待读')]
        expect('已执行 open', 'm')
        wait_for(lambda: (root/'log').read_text().splitlines()[-1] == str(paths[1]))
        assert generated.is_file()
        expect('没有可恢复的上个版本', '4', 'U')

        # Attachment panel: official slots are fixed, user attachments are CRUD
        # only, and deleting never removes the file on disk.
        extra1 = root / 'user-extra.txt'
        extra2 = root / 'user-replaced.md'
        extra1.write_text('first user file')
        extra2.write_text('# replaced user file\n')
        expect('PDF pull  缺失', '4', 'Home')
        screen = expect('添加用户附件', 'n')
        expect('已添加用户附件 · user-extra.txt', str(extra1), 'Enter')
        folder = root/'attachments'/'test1'
        first, = folder.glob('import-*/user-extra.txt')
        assert db.execute("SELECT role FROM files WHERE work_id='test1' AND path=?", (str(first),)).fetchone() == ('note',)
        assert not first.samefile(extra1)
        extra1.write_text('modified outside the library')
        assert first.read_text() == 'first user file'
        expect('替换用户附件 · user-extra.txt', 'e')
        expect('已替换用户附件 · user-replaced.md', str(extra2), 'Enter')
        second, = folder.glob('import-*/user-replaced.md')
        assert db.execute("SELECT role,version FROM files WHERE work_id='test1' AND path=?", (str(second),)).fetchone() == ('md', 2)
        assert not db.execute("SELECT 1 FROM files WHERE path IN (?,?,?)", (str(first),str(extra1),str(extra2))).fetchone()
        assert not second.samefile(extra2) and second.read_bytes() == extra2.read_bytes()
        extra2.rename(root/'moved-original.md')
        expect('已执行 open', 'o')
        wait_for(lambda: (root/'log').read_text().splitlines()[-1] == str(second))
        expect('删除附件？', 'd')
        tmux('send-keys', 'n')
        wait_for(lambda: '删除附件？' not in tmux('capture-pane', '-p'))
        assert db.execute("SELECT 1 FROM files WHERE path=?", (str(second),)).fetchone()
        expect('不会自动重建', 'd')
        screen = expect('已删除附件 · 用户附件', 'y')
        assert not db.execute("SELECT 1 FROM files WHERE path=?", (str(second),)).fetchone()
        assert first.is_file() and second.is_file()
        assert extra1.is_file() and (root/'moved-original.md').is_file()

        # Markdown pull is an official slot: delete the cached report row, then
        # Enter on the missing placeholder re-fetches it without a new work.
        expect('精确 · Fixture search result', 'Escape', 'f', 'Fixture search result', 'Enter')
        cached_work = cached
        before = Fixture.lookups.copy()
        expect('D 拉 MD', 'D', '3', 'D', '4')
        expect('重新拉取远端 Markdown？', 'Home', 'D')
        expect('D 拉 MD', 'n')
        assert Fixture.lookups == before
        expect('重新拉取远端 Markdown？', 'D')
        expect('已重新拉取 Markdown pull', 'y')
        assert len(Fixture.lookups) == len(before) + 1
        expect('官方附件，不能修改', 'e')
        report_before = db.execute("SELECT count(*) FROM files WHERE work_id=? AND role='remote-report'", (cached_work,)).fetchone()[0]
        assert report_before == 1
        expect('删除附件？', 'd')
        screen = expect('已删除附件 · Markdown pull', 'y')
        assert '可按 Enter 重建' in screen, screen
        assert db.execute("SELECT count(*) FROM files WHERE work_id=? AND role='remote-report'", (cached_work,)).fetchone()[0] == 0
        expect('没有对应附件', 'o')
        expect('已重新拉取 Markdown pull', 'D')
        expect('删除附件？', 'd')
        expect('已删除附件 · Markdown pull', 'y')
        screen = expect('已重新拉取 Markdown pull', 'Enter')
        assert db.execute("SELECT count(*) FROM files WHERE work_id=? AND role='remote-report'", (cached_work,)).fetchone()[0] == 1
        assert db.execute("SELECT count(*) FROM works WHERE work_id=?", (cached_work,)).fetchone()[0] == 1
        expect('Sample Paper', 'Escape', 'f', 'test1', 'Enter')

        # A curated provider item is editable; a cache item can only be archived.
        expect('精确 · Fixture search result', 'f', 'Fixture search result', 'Enter')
        expect('已更新文献 · Renamed fixture', 'e', 'DC', 'Renamed fixture', 'Enter')
        assert db.execute('SELECT origin,status FROM works WHERE work_id=?', (cached,)).fetchone() == (origin, 'curated')
        expect('Temporary cache item', 'r', 'alphaxiv:2401.45678', 'Enter')
        expect('已存入远端缓存', 'g')
        expect('d 删除缓存', '1', 'Home', 'j', 'j', 'Enter')
        expect('远端缓存不能编辑', 'e')
        expect('删除远端缓存？', 'd')
        before = Fixture.lookups.copy()
        screen = expect('已归档远端缓存', 'y')
        assert '0/0' in screen and Fixture.lookups == before, screen
        assert db.execute("SELECT status FROM works WHERE source_id='2401.45678'").fetchone() == ('archived',)
        assert (root/'remote/alphaxiv/2401.45678.md').is_file()
        expect('Sample Paper', '1', 'Home', 'Enter')
        tmux('resize-window','-x','54','-y','14')
        expect('Sample Paper', 'Escape')
        tmux('send-keys', 'q')
        for _ in range(40):
            if not tmux('list-sessions',check=False):
                break
            time.sleep(0.04)
        else:
            raise AssertionError('q did not exit')
        (root/'finished').touch()
        wait_for(lambda: (root/'survived').exists())
    finally:
        tmux('kill-server',check=False)  # only this test's isolated socket


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(('127.0.0.1',0), Fixture) as server:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            run(Path(temp), f'http://127.0.0.1:{server.server_port}')
        finally:
            server.shutdown()
