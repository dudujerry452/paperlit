"""Shared Playwright stealth/session layer for provider adapters.

Provider-specific URL validation and page checks stay in each adapter. This
module only owns the browser fingerprint, challenge-friendly startup, session
persistence, and PDF response capture. It never decides whether a URL belongs
to a provider.
"""
import json
import os
from pathlib import Path
import tempfile

CHALLENGE_MARKERS = (
    "just a moment",
    "checking your browser",
    "verify you are human",
    "attention required! | cloudflare",
    "cf-chl",
    "challenge-platform",
    "please complete the security check",
    "please enable cookies",
)

LOGIN_MARKERS = (
    "please sign in",
    "sign in to download",
    "log in to download",
    "login required",
    "access denied",
    "purchase this article",
    "subscribe to view",
    "institutional access",
    "请先登录",
    "登录后下载",
    "确认支付",
    "请先购买",
    "无下载权限",
)


def cache_json(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as tmp:
        json.dump(value, tmp)
        os.chmod(tmp.name, 0o600)
    os.replace(tmp.name, path)


def is_challenge_text(body, response_status=None, headers=None):
    headers = {str(k).lower(): str(v) for k, v in (headers or {}).items()}
    if headers.get("cf-mitigated", "").lower() == "challenge":
        return True
    if response_status not in (None, 403, 429, 503) and "text/html" not in headers.get("content-type", "").lower():
        return False
    text = (body or "").lower()
    return any(marker in text for marker in CHALLENGE_MARKERS) or (
        response_status in (403, 429, 503) and any(
            marker in text for marker in LOGIN_MARKERS + CHALLENGE_MARKERS
        )
    )


def is_challenge(page, response_status=None, headers=None):
    try:
        body = page.locator("body").inner_text(timeout=1500)
    except Exception:
        body = ""
    headers = {str(k).lower(): str(v) for k, v in (headers or {}).items()}
    if headers.get("cf-mitigated", "").lower() == "challenge":
        return True
    if not body:
        return response_status in (403, 429, 503) and bool(headers)
    return is_challenge_text(body, response_status, headers)


def looks_like_login_text(body):
    text = (body or "").lower()
    return any(marker in text for marker in LOGIN_MARKERS)


def looks_like_login(page):
    try:
        body = page.locator("body").inner_text(timeout=1500)
    except Exception:
        return False
    return looks_like_login_text(body)


def is_pdf_response(response):
    if response is None or response.status >= 400:
        return False
    headers = {str(k).lower(): str(v) for k, v in response.headers.items()}
    content_type = headers.get("content-type", "").lower()
    url = response.url.lower().split("?", 1)[0]
    return "application/pdf" in content_type or "application/octet-stream" in content_type and url.endswith(".pdf") or url.endswith(".pdf") and "html" not in content_type


def valid_pdf(path):
    try:
        path = Path(path)
        with path.open("rb") as f:
            magic = f.read(5)
        return magic == b"%PDF-" and path.stat().st_size > 1000
    except OSError:
        return False


class StealthBrowser:
    """Chromium context with desktop-like defaults and persistent scoped state.

    `allowed_url(url)` is an adapter responsibility. `filter_state(state)` can
    further limit cookies/origins before saving; by default state stays within
    the callback's trusted URLs.
    """

    def __init__(self, pw, *, state_path, allowed_url=lambda url: url.startswith("https://"),
                 locale="en-US", timezone_id="UTC"):
        self.pw = pw
        self.state_path = Path(state_path)
        self.allowed_url = allowed_url
        self.locale = locale
        self.timezone_id = timezone_id
        self.browser = None
        self.context = None
        self.visible = False

    def _user_agent(self):
        version = (getattr(self.browser, "version", "") or "134").split(".", 1)[0]
        return (
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
            f"(KHTML, like Gecko) Chrome/{version}.0.0.0 Safari/537.36"
        )

    def _init_script(self):
        languages = [self.locale, "en"]
        if self.locale == "en-US":
            languages = ["en-US", "en"]
        return """
Object.defineProperty(navigator, 'webdriver', {get: () => undefined});
Object.defineProperty(navigator, 'languages', {get: () => %s});
Object.defineProperty(navigator, 'plugins', {get: () => [1, 2, 3, 4, 5]});
window.chrome = window.chrome || {runtime: {}};
""" % json.dumps(languages)

    def launch(self, visible):
        if self.browser:
            self.browser.close()
        self.visible = visible
        self.browser = self.pw.chromium.launch(
            channel="chromium",
            headless=not visible,
            chromium_sandbox=True,
            args=[
                "--disable-blink-features=AutomationControlled",
                "--no-first-run",
                "--disable-features=Translate,IsolateOrigins,site-per-process",
                "--lang=" + self.locale,
            ],
        )
        state = str(self.state_path) if self.state_path.exists() else None
        self.context = self.browser.new_context(
            storage_state=state,
            user_agent=self._user_agent(),
            locale=self.locale,
            timezone_id=self.timezone_id,
            viewport={"width": 1366, "height": 900},
            accept_downloads=True,
            # Do not add Upgrade-Insecure-Requests: it is not CORS-safelisted
            # and forces a preflight that Cloudflare Turnstile rejects.
            extra_http_headers={"Accept-Language": f"{self.locale},en;q=0.8"},
        )
        self.context.set_default_timeout(20000)
        self.context.add_init_script(self._init_script())
        return self.context

    def filter_state(self, state):
        state["cookies"] = [
            c for c in state.get("cookies", [])
            if self.allowed_url("https://" + str(c.get("domain", "")).lstrip("."))
        ]
        state["origins"] = [
            o for o in state.get("origins", [])
            if self.allowed_url(str(o.get("origin", "")))
        ]
        return state

    def save(self):
        if self.context is None:
            return
        state = self.filter_state(self.context.storage_state())
        cache_json(self.state_path, state)

    def close(self):
        if self.browser:
            try:
                self.browser.close()
            finally:
                self.browser = None
                self.context = None
