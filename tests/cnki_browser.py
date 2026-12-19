"""Offline provider checks: intercept all Chromium requests, including verification."""
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from bs4 import BeautifulSoup
from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import cnki


class Adapter(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        patches = patch.multiple(cnki, CACHE=root, STATE=root / "session.json")
        patches.start()
        self.addCleanup(patches.stop)

    def test_journal(self):
        markup = """<title>测试刊</title><div class="paperDetail_tt">论文</div>
        <div class="paperDetail_author"><a onclick="clickAuthorAction()">作者</a>
        <a onclick="clickKeyWordAction()">关键词;</a></div>
        <div class="paperDetail_html pd1"><p>摘要</p></div>
        <div class="paperDetail_publish">[1] 作者.论文[J].测试刊,2026,10(3):1-9.</div>
        <iframe id="paperD" src="/document.pdf"></iframe>"""
        key = "abc." + "d" * 32
        r = cnki.journal_record(key, BeautifulSoup(markup, "html.parser"))
        self.assertEqual(r["pdf_url"], "https://abc.cbpt.cnki.net/document.pdf")
        self.assertEqual(r["keywords"], ["关键词"])
        self.assertEqual((r["volume"], r["issue"], r["pages"]), ("10", "3", "1-9"))
        self.assertEqual(r["abstract"], "摘要")
        self.assertFalse(cnki.trusted("https://evil.cnki.net.example/file"))

    def test_kns_title_skips_login_dialog_and_badge(self):
        markup = """<title>论文题目 - 中国知网</title><h1>自动登录</h1>
        <div class="brief"><div class="wx-tit"><h1>论文题目<span hidden>附视频</span></h1></div></div>
        <meta name="citation_publication_date" content="2026">"""
        key = "kns.CJFD.CJFD2026.TEST"
        record = cnki.kns_record(key, BeautifulSoup(markup, "html.parser"))
        self.assertEqual(record["title"], "论文题目")
        self.assertEqual(record["published"], "2026")
        with self.assertRaises(SystemExit):
            cnki.kns_record(key, BeautifulSoup("<title>错误 - 中国知网</title><h1>登录</h1>", "html.parser"))

    def test_opaque_link_stays_private(self):
        soup = BeautifulSoup("""<table class="result-table-list"><tbody><tr><td class="name">
        <a href="/kb?v=private">新论文</a></td></tr></tbody></table>""", "html.parser")
        row = cnki.parse_rows(soup, 1)[0]
        self.assertIsNone(row["url"])
        self.assertNotIn("private", row["id"])
        self.assertTrue(cnki.detail_url(row["id"]).endswith("?v=private"))
        self.assertEqual((cnki.CACHE / row["id"]).stat().st_mode & 0o077, 0)

    def test_public_match_requires_identity_and_is_unambiguous(self):
        item = dict(title="论文", authors=["甲"], venue="期刊", pdf_url="https://a.cnki.net/a.pdf")
        key = "abc." + "a" * 32
        cnki.remember_journal(dict(item, id=key))
        self.assertEqual(cnki.known_journal("论文", ["甲"], "期刊"), key)
        self.assertIsNone(cnki.known_journal("论文", ["乙"], "期刊"))
        self.assertIsNone(cnki.known_journal("论文", ["甲"], "另一期刊"))
        cnki.remember_journal(dict(item, id="abc." + "b" * 32))
        self.assertIsNone(cnki.known_journal("论文", ["甲"], "期刊"))

    def test_manual_window_and_resume(self):
        # A local verification fixture stands in for the human action. Never contacts CNKI.
        launches = []
        launch = cnki.Browser.launch

        def serve(route):
            url = route.request.url
            if url == cnki.HOME:
                html = """<input id="txt_SearchText"><a class="search-btn"
                href="https://kns.cnki.net/verify/home">搜索</a>"""
            elif url.endswith("/verify/home"):
                html = "安全验证"
                if launches[-1]:
                    html += '<script>setTimeout(()=>location.href="/results", 950)</script>'
            elif url.endswith("/results"):
                html = """<table class="result-table-list"><tbody><tr>
                <td class="name"><a href="/detail?dbcode=CJFD&dbname=CJFD2026&filename=TEST">论文</a></td>
                <td class="author"><a>作者</a></td></tr></tbody></table>"""
            else:
                return route.abort()
            route.fulfill(content_type="text/html; charset=utf-8", body=html)

        def offline_launch(browser, visible):
            launches.append(visible)
            launch(browser, False)  # CI has no physical display.
            browser.visible = visible
            browser.context.route("**/*", serve)

        with sync_playwright() as pw, patch.object(cnki.Browser, "launch", offline_launch):
            browser = cnki.Browser(pw)
            try:
                rows = browser.search("论文", 1)
            finally:
                browser.browser.close()
        self.assertEqual(launches, [False, True])
        self.assertEqual(rows[0]["id"], "kns.CJFD.CJFD2026.TEST")
        self.assertEqual(rows[0]["authors"], ["作者"])
        self.assertEqual(cnki.STATE.stat().st_mode & 0o077, 0)


if __name__ == "__main__":
    unittest.main()
