"""Generic PDF download adapter using the shared stealth browser session.

The Rust adapter passes only candidate URLs chosen by the source adapter.
This script never queries metadata sources and never writes the catalog.
stdout is one JSON object; interactive prompts go to stderr.
"""
import base64
import json
import os
from pathlib import Path
import sys
import tempfile
from time import monotonic
from urllib.parse import urlsplit

from browser_guard import (
    StealthBrowser,
    is_challenge_text,
    is_pdf_response,
    looks_like_login_text,
    valid_pdf,
)

TIMEOUT = float(os.getenv("PAPERLIT_BROWSER_TIMEOUT", "600"))

FETCH_JS = """
async (url) => {
  const r = await fetch(url, {credentials: 'include', redirect: 'follow', cache: 'no-store'});
  const ab = await r.arrayBuffer();
  const bytes = new Uint8Array(ab);
  const headers = Object.fromEntries(r.headers.entries());
  const isPdf = bytes.length >= 5 && bytes[0] === 37 && bytes[1] === 80 &&
                bytes[2] === 68 && bytes[3] === 70 && bytes[4] === 45;
  if (isPdf) {
    let binary = '';
    const chunk = 32768;
    for (let i = 0; i < bytes.length; i += chunk) {
      binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }
    return {status: r.status, url: r.url, headers, size: bytes.length, data: btoa(binary)};
  }
  return {status: r.status, url: r.url, headers, size: bytes.length,
          text: new TextDecoder().decode(bytes.slice(0, 200000))};
}
"""


def stop(message, code="network"):
    print(json.dumps({"ok": False, "code": code, "message": message}))
    raise SystemExit(5)


def check_url(url):
    u = urlsplit(url)
    if u.scheme not in ("https", "http") or not u.hostname or u.username or u.password:
        stop("PDF 链接无效。", "no-pdf")
    return u


def safe_id(value):
    return "".join(c if c.isalnum() or c in "-_" else "_" for c in value)


def allowed_scope(urls):
    hosts = set()
    for url in urls:
        host = check_url(url).hostname.lower()
        hosts.add(host)
        if host.count(".") >= 2:
            hosts.add(host.split(".", 1)[1])
    return hosts


def save_bytes(data, target):
    if len(data) <= 1000 or not data.startswith(b"%PDF-"):
        return False
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=target.parent, suffix=".pdf.part", delete=False) as tmp:
        tmp.write(data)
    os.replace(tmp.name, target)
    return valid_pdf(target)


class PdfAdapter(StealthBrowser):
    def __init__(self, pw, *, state_path, urls, executable_path=None):
        self.hosts = allowed_scope(urls)
        super().__init__(
            pw,
            state_path=state_path,
            allowed_url=self.allowed,
            locale="en-US",
            timezone_id="UTC",
            executable_path=executable_path,
        )

    def allowed(self, url):
        u = urlsplit(url)
        if u.scheme not in ("https", "http") or not u.hostname or u.username or u.password:
            return False
        host = u.hostname.lower()
        return any(host == h or host.endswith("." + h) for h in self.hosts)


class Capture:
    def __init__(self):
        self.responses = []
        self.downloads = []
        self.last_status = None
        self.last_headers = {}
        self.last_url = None

    def attach(self, page):
        page.on("download", lambda download: self.downloads.append(download))
        page.on("response", self.observe)
        return page

    def observe(self, response):
        if response.request.resource_type == "document":
            self.last_status = response.status
            self.last_headers = response.headers
            self.last_url = response.url
        # Chrome's built-in PDF viewer fetches the document through an
        # extension URL, so do not restrict PDF capture to resource_type=document.
        if is_pdf_response(response):
            self.responses.append(response)

    def take(self, target):
        for download in self.downloads:
            try:
                target.parent.mkdir(parents=True, exist_ok=True)
                with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
                    staged = Path(tmp) / "article.pdf"
                    download.save_as(staged)
                    if valid_pdf(staged):
                        os.replace(staged, target)
                        return True
            except Exception:
                pass
        for response in self.responses:
            try:
                if save_bytes(response.body(), target):
                    return True
            except Exception:
                pass
        return False


class PdfBrowser(PdfAdapter):
    def __init__(self, pw, *, state_path, urls, chrome_path=None, timeout=None):
        super().__init__(
            pw,
            state_path=state_path,
            urls=urls,
            executable_path=chrome_path,
        )
        self.timeout = TIMEOUT if timeout is None else float(timeout)

    def fetch_via_page(self, page, url, target):
        try:
            result = page.evaluate(FETCH_JS, url)
        except Exception:
            if page.url.startswith("chrome-error:"):
                return False, "network", "无法打开 PDF 地址。"
            return False, "network", "浏览器无法完成 PDF 请求。"
        if "data" in result:
            try:
                raw = base64.b64decode(result["data"])
            except Exception:
                return False, "non-pdf", "浏览器返回了无效 PDF 数据。"
            if save_bytes(raw, target):
                return True, None, None
            return False, "non-pdf", "下载结果不是有效 PDF。"
        status = result.get("status")
        headers = result.get("headers") or {}
        text = result.get("text") or ""
        if is_challenge_text(text, status, headers):
            return False, "challenge", "需要人机验证。"
        if status in (401,):
            return False, "login", "需要登录或没有下载权限。"
        if status in (403, 429):
            return False, "challenge", "需要人机验证或登录。"
        if status in (404, 410):
            return False, "no-pdf", f"PDF 地址返回 HTTP {status}。"
        if looks_like_login_text(text):
            return False, "login", "需要登录或没有下载权限。"
        return False, "non-pdf", "PDF 地址返回了网页，而非 PDF。"

    def settle_page(self, page, capture, url, target, wait=1.2):
        deadline = monotonic() + wait
        while monotonic() < deadline:
            if capture.take(target):
                return True, None, None
            page.wait_for_timeout(250)
        return self.fetch_via_page(page, url, target)

    def attempt(self, page, capture, url, target):
        try:
            page.goto(url, wait_until="commit", timeout=8000)
        except Exception:
            if page.url.startswith("chrome-error:"):
                return False, "network", "无法打开 PDF 地址。"
        return self.settle_page(page, capture, url, target)

    def wait_visible(self, url, target):
        print(
            "PDF: 请在弹出的 Chromium 中完成人机验证或登录；"
            "完成后会自动下载，关闭窗口可取消。",
            file=sys.stderr,
            flush=True,
        )
        capture = Capture()
        page = None
        try:
            self.save()
            self.launch(True)
            page = capture.attach(self.context.new_page())
            try:
                page.goto(url, wait_until="commit", timeout=8000)
            except Exception:
                pass
            deadline = monotonic() + self.timeout
            last_try = 0.0
            last_url = page.url
            stable_since = monotonic()
            host = urlsplit(url).hostname.lower()
            last_clearance = None
            clearance_changes = 0
            while monotonic() < deadline:
                if capture.take(target):
                    self.save()
                    return True, None, None
                if not self.browser or not self.browser.is_connected():
                    return False, "cancelled", "已关闭浏览器，取消 PDF 拉取。"
                if page.is_closed():
                    return False, "cancelled", "已关闭验证窗口，取消 PDF 拉取。"
                now = monotonic()
                try:
                    current_url = page.url
                    body = page.locator("body").inner_text(timeout=500)
                    password = page.locator("input[type=password]").count() > 0
                except Exception:
                    page.wait_for_timeout(400)
                    continue
                if current_url != last_url:
                    last_url = current_url
                    stable_since = now
                clearances = tuple(sorted(
                    c.get("value", "")
                    for c in self.context.cookies()
                    if c.get("name") == "cf_clearance"
                    and (host == c.get("domain", "").lstrip(".").lower()
                         or host.endswith("." + c.get("domain", "").lstrip(".").lower()))
                ))
                if clearances and clearances != last_clearance:
                    if last_clearance is not None:
                        clearance_changes += 1
                    last_clearance = clearances
                    if clearance_changes >= 1:
                        return False, "challenge-loop", (
                            "Cloudflare 验证反复循环：可能被识别为自动化浏览器，"
                            "或代理出口/会话不稳定，请检查浏览器与网络设置"
                        )
                # Never issue network requests while Cloudflare or a login
                # form is still active; repeated fetches can reset Turnstile.
                waiting = (
                    is_challenge_text(body)
                    or looks_like_login_text(body)
                    or password
                    or "__cf_chl" in current_url
                    or (not body.strip() and not current_url.lower().split("?", 1)[0].endswith(".pdf"))
                    or now - stable_since < 0.8
                )
                if not waiting and now - last_try >= 1.2:
                    last_try = now
                    ok, code, message = self.fetch_via_page(page, url, target)
                    if ok:
                        self.save()
                        return True, None, None
                    if code in ("no-pdf", "non-pdf"):
                        return False, code, message
                page.wait_for_timeout(400)
            self.save()
            return False, "timeout", "等待人工验证或登录超时。"
        except Exception:
            return False, "browser-unavailable", "无法打开浏览器验证窗口，请检查图形桌面（WSL 需要 WSLg）。"

    def run(self, urls, target):
        # Real Chrome already knows the HTTP request failed; go straight to
        # the visible context instead of sending a detectable headless request.
        if self.executable_path:
            last = (False, "network", "所有 PDF 地址都下载失败。")
            for url in urls:
                ok, code, message = self.wait_visible(url, target)
                if ok:
                    return True, None, None
                last = (False, code, message)
                if code in ("no-pdf", "non-pdf", "challenge-loop"):
                    return last
            return last
        try:
            self.launch(False)
        except Exception:
            return False, "browser-unavailable", "无法启动浏览器，请检查图形环境与浏览器配置。"
        capture = Capture()
        page = capture.attach(self.context.new_page())
        for url in urls:
            ok, code, message = self.attempt(page, capture, url, target)
            if ok:
                self.save()
                return True, None, None
            if code in ("challenge", "login"):
                ok, code2, message2 = self.wait_visible(url, target)
                if ok:
                    return True, None, None
                if code2 not in ("browser-unavailable",):
                    return False, code2, message2
                return False, "browser-unavailable", message2
            if code == "network" and len(urls) > 1:
                continue
            return False, code, message
        return False, "network", "所有 PDF 地址都下载失败。"


def require_chrome(request):
    raw = request.get("chrome_path")
    if not isinstance(raw, str) or not raw.strip():
        stop(
            "未设置 Chrome 路径，请按 5 打开设置页配置 Chrome 路径。",
            "chrome-unconfigured",
        )
    path = Path(raw).expanduser()
    if not path.is_file() or not os.access(path, os.X_OK):
        stop(
            f"Chrome 路径不存在或不可执行：{path}；请按 5 打开设置页检查 Chrome 路径。",
            "chrome-missing",
        )
    return str(path)


def main():
    request = json.loads(sys.argv[1])
    urls = [url for url in request.get("urls", []) if isinstance(url, str)]
    if not urls:
        stop("没有可用的 PDF 地址。", "no-pdf")
    target = Path(request["target"])
    source = request.get("source", "unknown")
    host = check_url(urls[0]).hostname.lower()
    root = Path(os.getenv("PAPERLIT_BROWSER_CACHE") or (
        Path(os.getenv("XDG_CACHE_HOME") or Path.home() / ".cache") / "paperlit/browser"
    ))
    state_path = root / f"{safe_id(source)}-{safe_id(host)}.json"
    chrome_path = require_chrome(request)
    try:
        timeout = float(request.get("timeout", os.getenv("PAPERLIT_BROWSER_TIMEOUT", "600")))
    except (TypeError, ValueError):
        timeout = TIMEOUT
    try:
        from patchright.sync_api import sync_playwright
    except ModuleNotFoundError:
        stop(
            "缺少 Patchright，请使用带 Patchright 的 Python 环境。",
            "browser-unavailable",
        )
    try:
        with sync_playwright() as pw:
            browser = PdfBrowser(
                pw,
                state_path=state_path,
                urls=urls,
                chrome_path=chrome_path,
                timeout=timeout,
            )
            try:
                ok, code, message = browser.run(urls, target)
            finally:
                browser.close()
    except Exception as exc:
        text = str(exc).lower()
        if any(word in text for word in ("xserver", "display", "headless", "ozone", "wayland")):
            stop("无法打开有头浏览器，请检查桌面图形环境（WSL 需要 WSLg）。", "browser-unavailable")
        stop(f"浏览器下载失败（{type(exc).__name__}）。", "browser-unavailable")
    if ok:
        print(json.dumps({"ok": True, "target": str(target)}))
    else:
        stop(message, code)


if __name__ == "__main__":
    try:
        main()
    except SystemExit:
        raise
    except Exception as exc:
        print(json.dumps({"ok": False, "code": "browser-unavailable",
                          "message": f"PDF 浏览器适配器失败（{type(exc).__name__}）。"}))
        raise SystemExit(5)
