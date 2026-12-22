"""Offline checks for the shared stealth browser and generic PDF adapter."""
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from contextlib import redirect_stdout
import unittest
from unittest.mock import patch

from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import browser_guard
import pdf_fetch

PDF = b"%PDF-1.4\n" + (b"% paperlit fixture padding\n" * 80) + b"%%EOF\n"


class Guard(unittest.TestCase):
    def test_state_is_scoped_and_private(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            browser = browser_guard.StealthBrowser(
                None,
                state_path=root / "session.json",
                allowed_url=lambda url: url.startswith("https://publisher.test"),
            )
            state = {
                "cookies": [
                    {"name": "ok", "value": "1", "domain": ".publisher.test"},
                    {"name": "bad", "value": "1", "domain": "evil.test"},
                ],
                "origins": [
                    {"origin": "https://publisher.test"},
                    {"origin": "https://evil.test"},
                ],
            }
            filtered = browser.filter_state(state)
            self.assertEqual([c["name"] for c in filtered["cookies"]], ["ok"])
            self.assertEqual([o["origin"] for o in filtered["origins"]], ["https://publisher.test"])
            browser_guard.cache_json(root / "session.json", filtered)
            self.assertEqual((root / "session.json").stat().st_mode & 0o077, 0)
            self.assertEqual(root.stat().st_mode & 0o077, 0)

    def test_challenge_and_login_detection(self):
        class Body:
            def __init__(self, text):
                self.text = text

            def inner_text(self, timeout=None):
                return self.text

        class Page:
            def __init__(self, text):
                self.body = Body(text)

            def locator(self, selector):
                return self.body

        self.assertTrue(browser_guard.is_challenge(Page("Just a moment..."), 403, {}))
        self.assertTrue(browser_guard.is_challenge(Page("ok"), 200, {"cf-mitigated": "challenge"}))
        self.assertFalse(browser_guard.is_challenge(Page("open paper"), 200, {}))
        self.assertTrue(browser_guard.looks_like_login(Page("Please sign in to download")))

    def test_user_agent_matches_chrome_reduction(self):
        class Browser:
            version = "143.0.7499.4"

        browser = browser_guard.StealthBrowser(None, state_path=Path("/tmp/unused-state.json"))
        browser.browser = Browser()
        ua = browser._user_agent()
        self.assertIn("Chrome/143.0.0.0", ua)
        self.assertNotIn("7499", ua)


class Adapter(unittest.TestCase):
    def test_manual_window_and_pdf_capture(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            target = root / "paper.pdf"
            launches = []
            launch = pdf_fetch.PdfBrowser.launch

            def serve(route):
                url = route.request.url
                if not url.endswith("/paper.pdf"):
                    return route.abort()
                if launches[-1]:
                    route.fulfill(
                        status=200,
                        headers={"content-type": "application/pdf"},
                        body=PDF,
                    )
                else:
                    route.fulfill(
                        status=403,
                        headers={"content-type": "text/html; charset=utf-8", "cf-mitigated": "challenge"},
                        body="<title>Just a moment...</title>",
                    )

            def offline_launch(browser, visible):
                launches.append(visible)
                launch(browser, False)  # CI has no physical display.
                browser.visible = visible
                browser.context.route("https://publisher.test/**", serve)
                browser.context.add_cookies([
                    {"name": "ok", "value": "1", "domain": ".publisher.test", "path": "/"},
                    {"name": "bad", "value": "1", "domain": "evil.test", "path": "/"},
                ])

            urls = ["https://publisher.test/paper.pdf"]
            with sync_playwright() as pw, patch.object(pdf_fetch.PdfBrowser, "launch", offline_launch):
                browser = pdf_fetch.PdfBrowser(pw, state_path=root / "state.json", urls=urls)
                try:
                    ok, code, message = browser.run(urls, target)
                finally:
                    browser.close()
            self.assertTrue(ok, (code, message))
            self.assertEqual(launches, [False, True])
            self.assertTrue(target.read_bytes().startswith(b"%PDF-"))
            state = json.loads((root / "state.json").read_text())
            self.assertEqual([c["name"] for c in state["cookies"]], ["ok"])
            self.assertEqual((root / "state.json").stat().st_mode & 0o077, 0)

    def test_scope_rejects_other_hosts(self):
        with patch.dict(os.environ, {"PAPERLIT_BROWSER_CACHE": "/tmp/unused"}):
            adapter = pdf_fetch.PdfAdapter(
                None,
                state_path=Path("/tmp/unused/state.json"),
                urls=["https://dl.acm.org/doi/pdf/10.1145/x"],
            )
            self.assertTrue(adapter.allowed("https://dl.acm.org/files/x.pdf"))
            self.assertTrue(adapter.allowed("https://cdn.acm.org/x.pdf"))
            self.assertFalse(adapter.allowed("https://evil.example/x.pdf"))
            self.assertFalse(adapter.allowed("file:///etc/passwd"))


class ChromeSettings(unittest.TestCase):
    def test_require_chrome_path_errors(self):
        for request, code in [
            ({}, "chrome-unconfigured"),
            ({"chrome_path": "/definitely/missing/chrome"}, "chrome-missing"),
        ]:
            out = io.StringIO()
            with redirect_stdout(out), self.assertRaises(SystemExit) as raised:
                pdf_fetch.require_chrome(request)
            self.assertEqual(raised.exception.code, 5)
            self.assertEqual(json.loads(out.getvalue())["code"], code)
        self.assertEqual(
            pdf_fetch.require_chrome({"chrome_path": "/bin/sh"}), "/bin/sh"
        )

    def test_main_reports_missing_chrome_before_browser_import(self):
        script = Path(__file__).resolve().parents[1] / "scripts/pdf_fetch.py"
        request = json.dumps({
            "source": "openalex",
            "id": "W1",
            "urls": ["https://publisher.test/paper.pdf"],
            "target": "/tmp/paperlit-test-unused.pdf",
        })
        result = subprocess.run(
            [sys.executable, str(script), request],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 5, result.stderr)
        payload = json.loads(result.stdout)
        self.assertEqual(payload["code"], "chrome-unconfigured")
        self.assertIn("按 5", payload["message"])


if __name__ == "__main__":
    unittest.main()
