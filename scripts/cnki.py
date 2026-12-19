"""CNKI provider. stdout is the JSON protocol; interaction is in Chromium."""
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from time import monotonic
from urllib.parse import parse_qs, urlencode, urljoin, urlsplit

from bs4 import BeautifulSoup

CACHE = Path(os.getenv("XDG_CACHE_HOME") or Path.home() / ".cache") / "paperlit/cnki"
STATE = CACHE / "session.json"
JOURNAL = re.compile(r"([a-z0-9-]{1,63})\.([a-f0-9]{32})")
KNS = re.compile(r"kns\.([A-Za-z0-9_]{1,24})\.([A-Za-z0-9_]{1,48})\.([A-Za-z0-9_-]{1,80})")
HOME = "https://www.cnki.net/"


def stop(message, code=5):
    print("CNKI:", message, file=sys.stderr, flush=True)
    raise SystemExit(code)


def cache_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as tmp:
        json.dump(value, tmp)
    os.replace(tmp.name, path)


def trusted(url):
    u = urlsplit(url)
    return (u.scheme == "https" and (u.hostname or "").endswith(".cnki.net")
            and not u.username and not u.password and "\\" not in u.netloc)


def journal_url(match):
    return f"https://{match[1]}.cbpt.cnki.net/portal/journal/portal/client/paper/{match[2]}"


def kns_url(match):
    params = dict(zip(("dbcode", "dbname", "filename"), match.groups()))
    return "https://kns.cnki.net/kcms2/article/abstract?" + urlencode(params)


def detail_url(key):
    if match := JOURNAL.fullmatch(key):
        return journal_url(match)
    if match := KNS.fullmatch(key):
        return kns_url(match)
    if not re.fullmatch(r"kns-[0-9a-f]{40}", key):
        stop("无效的知网编号，请使用 remote 返回的 cnki:<id>。", 2)
    path = CACHE / key
    if not path.exists():
        stop("此记录只有临时详情链接，请重新检索。", 3)
    url = json.loads(path.read_text())["url"]
    if not trusted(url) or urlsplit(url).hostname != "kns.cnki.net":
        stop("详情链接无效。")
    return url


def text(node, selector):
    element = node.select_one(selector)
    return element.get_text(strip=True) if element else ""


def values(node, selector):
    return [s for a in node.select(selector) if (s := a.get_text(strip=True).strip(";； "))]


def citation_fields(line):
    m = re.search(r"(\d{4})\s*,?\s*(\d*)\s*[（(](\d+)[）)]\s*[:：]?\s*([\d–页,+-]*)", line)
    if not m:
        return {}
    return dict(volume=m[2] or None, issue=m[3], pages=m[4] or None)


def journal_record(key, soup):
    title = text(soup, ".paperDetail_tt")
    if not title:
        stop("未找到期刊题名，未把错误页当作论文。")
    url = detail_url(key)
    pdf = soup.select_one("iframe#paperD[src]")
    pdf_url = urljoin(url, pdf["src"]) if pdf else ""
    date = text(soup, ".paperDetail_publicationTime") or text(soup, ".paperDetail_publishTimeDate")
    date = re.search(r"\d{4}(?:-\d\d-\d\d)?", date)
    doi = re.search(r"10\.\d{4,9}/\S+", text(soup, ".paperDetail_doi"))
    citation = text(soup, ".paperDetail_publish")
    return dict(id=key, title=title, url=url, venue=text(soup, "title"),
                authors=values(soup, ".paperDetail_author a[onclick*='clickAuthorAction']"),
                keywords=values(soup, ".paperDetail_author a[onclick*='clickKeyWordAction']"),
                abstract=text(soup, ".paperDetail_html.pd1 p") or None,
                published=date[0] if date else None, doi=doi[0] if doi else None,
                pdf_url=pdf_url if trusted(pdf_url) else None, **citation_fields(citation))


def pdf_citation(venue, path):
    """Only infer a page range if both printed numbers agree with the PDF size."""
    from pdfminer.high_level import extract_text
    from pdfminer.pdfpage import PDFPage
    with open(path, "rb") as f:
        count = sum(1 for _ in PDFPage.get_pages(f))
    pages = extract_text(path, page_numbers=sorted({0, 1, count - 1})).strip().split("\f")
    result = {}
    if venue:
        issue = re.search("《" + re.escape(venue) + r"》\s*\d{4}\s*年\s*第\s*(\d+)\s*期", "".join(pages))
        if issue:
            result["issue"] = issue[1]

    def folios(page):
        lines = [s.strip() for s in page.splitlines() if s.strip()]
        return {int(s) for s in lines[:2] + lines[-2:] if re.fullmatch(r"\d{1,5}", s)}
    pairs = [(a, b) for a in folios(pages[0]) for b in folios(pages[-1]) if b - a + 1 == count]
    if len(pairs) == 1:
        result["pages"] = "%d-%d" % pairs[0]
    return result


def journal_index(title, authors, venue):
    # Link only known public records, not guesses derived from journal abbreviations.
    if not (title and authors and venue):
        return None
    identity = json.dumps([title, authors, venue]).encode()
    return CACHE / ("journal-" + hashlib.sha256(identity).hexdigest())


def remember_journal(record):
    path = journal_index(record["title"], record["authors"], record["venue"])
    if path and record.get("pdf_url"):
        keys = set(json.loads(path.read_text())) if path.is_file() else set()
        keys.add(record["id"])
        cache_json(path, sorted(keys))
    return record


def known_journal(title, authors, venue):
    path = journal_index(title, authors, venue)
    if path and path.is_file():
        keys = json.loads(path.read_text())
        if len(keys) == 1 and JOURNAL.fullmatch(keys[0]):
            return keys[0]
    return None


def parse_rows(soup, limit):
    rows = []
    for row in soup.select("table.result-table-list tbody tr"):
        a = row.select_one("a.fz14[href], td.name a[href]")
        if not a:
            continue
        url = urljoin("https://kns.cnki.net/", a["href"])
        if not trusted(url) or urlsplit(url).hostname != "kns.cnki.net":
            continue
        title = a.get_text(strip=True)
        authors = values(row, "td.author a")
        venue, date = text(row, "td.source"), text(row, "td.date")
        params = {k.lower(): v[0] for k, v in parse_qs(urlsplit(url).query).items()}
        key = "kns." + ".".join(params.get(k, "") for k in ("dbcode", "dbname", "filename"))
        journal = known_journal(title, authors, venue)
        if journal:
            key, public_url = journal, detail_url(journal)
        elif match := KNS.fullmatch(key):
            public_url = kns_url(match)
        else:
            # Opaque query strings may be session-bound. Never print/store them in the catalog.
            fingerprint = json.dumps([title, authors, venue, date]).encode()
            key = "kns-" + hashlib.sha256(fingerprint).hexdigest()[:40]
            cache_json(CACHE / key, dict(url=url, title=title, authors=authors, venue=venue))
            public_url = None
        rows.append(dict(id=key, title=title, authors=authors, venue=venue,
                         published=date or None, url=public_url))
        if len(rows) == limit:
            break
    if not rows and not re.search("未找到|没有找到|暂无结果|共找到[ ]*0", soup.get_text(strip=True)):
        stop("未能解析知网结果表，可能页面已变化。")
    return rows


KNS_HEADING = ".brief h1, .wx-tit h1"


def kns_record(key, soup):
    # A login dialog can precede the article, and its heading can have a hidden badge.
    heading = text(soup, KNS_HEADING)
    page_title = text(soup, "title")
    title = heading
    if heading and page_title.endswith(" - 中国知网"):
        title = page_title.removesuffix(" - 中国知网").strip()
    if not title:
        stop("未找到详情页标题。")
    if key.startswith("kns-") and title != json.loads((CACHE / key).read_text())["title"]:
        stop("详情题名与检索记录不符。")

    def meta(name):
        node = soup.select_one(f'meta[name="citation_{name}"]')
        return node.get("content") if node else None

    source = text(soup, ".top-tip, .doc-top")
    date = meta("publication_date") or re.search(r"\d{4}", source)
    first, last = meta("firstpage"), meta("lastpage")
    citation = citation_fields(source)
    if first and last:
        citation["pages"] = f"{first}-{last}"
    for field in ("volume", "issue"):
        if value := meta(field):
            citation[field] = value
    authors = [n["content"] for n in soup.select('meta[name="citation_author"][content]')]
    record = dict(id=key, title=title, url=detail_url(key) if KNS.fullmatch(key) else None,
                  authors=authors or values(soup, "#authorpart a, .author a"),
                  venue=meta("journal_title") or text(soup, ".top-tip a") or None,
                  published=date[0] if isinstance(date, re.Match) else date,
                  abstract=text(soup, "#ChDivSummary, .abstract-text") or None,
                  doi=meta("doi") or text(soup, "#doi") or None,
                  keywords=values(soup, ".keywords a, .keywords .keyword"), **citation)
    return record


def verification(url, message):
    return (urlsplit(url).path.startswith(("/verify/", "/captcha/"))
            or any(word in message for word in ("安全验证", "请完成验证", "请拖动滑块", "请完成下方验证")))


def check(page):
    if not trusted(page.url):
        stop("页面已离开知网，停止。")
    body = page.locator("body").inner_text(timeout=5000)
    if verification(page.url, body):
        raise Challenge(page)
    if re.search(r"请先登录|确认支付|请先购买|无下载权限|访问过于频繁|余额不足", body):
        stop("页面要求登录、付款或限制访问，停止。")


class Challenge(Exception):
    pass


class Browser:
    def __init__(self, playwright):
        self.pw = playwright
        self.browser = None
        self.visible = False
        self.launch(False)

    def launch(self, visible):
        if self.browser:
            self.browser.close()
        self.visible = visible
        self.browser = self.pw.chromium.launch(channel="chromium", headless=not visible,
                                               chromium_sandbox=True)
        self.context = self.browser.new_context(storage_state=str(STATE) if STATE.exists() else None)
        self.context.set_default_timeout(20000)
        self.document_error = None
        self.context.on("response", self.observe_response)

    def observe_response(self, response):
        if response.request.resource_type == "document" and trusted(response.url):
            self.document_error = response.status if response.status >= 400 else None

    def check_status(self):
        if self.document_error:
            stop(f"知网页面返回 HTTP {self.document_error}，请检查访问权限或使用期刊官网链接。")

    def save(self):
        state = self.context.storage_state()
        state["cookies"] = [c for c in state["cookies"]
                            if c["domain"].lstrip(".") == "cnki.net" or c["domain"].endswith(".cnki.net")]
        state["origins"] = [o for o in state["origins"] if trusted(o["origin"])]
        cache_json(STATE, state)

    def verify(self, url, listen=None):
        if self.visible:
            stop("再次要求验证，停止。")
        print("CNKI: 请在弹出的 Chromium 中完成人工验证；命令将等待并自动继续，关闭窗口可取消。",
              file=sys.stderr, flush=True)
        self.save()
        self.launch(True)
        if listen:
            self.context.on("page", listen)
        page = self.context.new_page()
        page.goto(url, wait_until="domcontentloaded")
        while True:
            try:
                check(page)
                self.save()
                return page
            except Challenge:
                page.wait_for_timeout(600)

    def ready(self, page, selector):
        deadline = monotonic() + 25
        while True:
            if page.url.startswith("chrome-error:"):
                self.check_status()
            if page.url == "about:blank" and monotonic() < deadline:
                page.wait_for_timeout(200)
                continue
            try:
                check(page)
            except Challenge:
                page = self.verify(page.url)
                deadline = monotonic() + 25
                continue
            if page.locator(selector).count():
                return page
            if monotonic() >= deadline:
                stop("等待页面超时，未得到预期内容。")
            page.wait_for_timeout(350)

    def open(self, url, selector):
        from playwright.sync_api import Error
        page = self.context.new_page()
        try:
            page.goto(url, wait_until="domcontentloaded")
        except Error:
            self.check_status()
            raise
        return self.ready(page, selector)

    def search(self, query, limit):
        page = self.open(HOME, "#txt_SearchText")
        field = page.locator("#txt_SearchText")
        field.fill(query)
        field.press("Escape")
        page.locator(".search-btn").click()
        page.wait_for_timeout(700)
        result = self.ready(self.context.pages[-1],
                            "table.result-table-list tbody tr, .no-result, .no-content, .noResult")
        return parse_rows(BeautifulSoup(result.content(), "html.parser"), limit)

    def download(self, request, target):
        key, title = request["id"], request["title"]
        if JOURNAL.fullmatch(key):
            matches = [r for r in self.search(title, 50) if r["title"] == title]
            if len(matches) != 1:
                stop("机构检索没有唯一同名结果，不下载。")
            key = matches[0]["id"]
        page = self.open(detail_url(key), KNS_HEADING)
        heading = page.locator(KNS_HEADING)
        if heading.count() != 1 or heading.inner_text().strip() != title:
            stop("详情题名不匹配，不下载。")
        button = page.locator("a#pdfDown:visible")
        if button.count() != 1 or re.sub(r"\s+", "", button.inner_text()).upper() != "PDF下载":
            stop("没有明确的 PDF 下载入口。")
        downloads = []

        def listen(tab):
            tab.on("download", lambda item: downloads.append(item))
        listen(page)
        self.context.on("page", listen)
        button.click()
        deadline = monotonic() + 35
        while not downloads:
            page.wait_for_timeout(350)
            tab = self.context.pages[-1]
            if not downloads and tab.url != "about:blank":
                try:
                    check(tab)
                except Challenge:
                    page = self.verify(tab.url, listen)
                    deadline = monotonic() + 35
            if monotonic() > deadline:
                stop("没有收到浏览器下载。")
        with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
            path = Path(tmp) / "article.pdf"
            downloads[0].save_as(path)
            with path.open("rb") as f:
                if f.read(5) != b"%PDF-" or path.stat().st_size < 1000:
                    stop("响应不是 PDF。")
            os.replace(path, target)
        return True


def main(action, value, arg):
    if action == "citation":
        return pdf_citation(value, arg)
    if action == "detail":
        url = detail_url(value)
        if value.startswith("kns-"):
            item = json.loads((CACHE / value).read_text())
            known = known_journal(item["title"], item.get("authors"), item.get("venue"))
            if known:
                record = main("detail", known, "")
                if all(record[k] == item[k] for k in ("title", "authors", "venue")):
                    return dict(record, id=value)
        if JOURNAL.fullmatch(value):
            import requests
            response = requests.get(url, timeout=20)
            if response.status_code == 404:
                stop("期刊记录不存在。", 3)
            response.raise_for_status()
            if not trusted(response.url):
                stop("期刊跳转到未知站点。")
            soup = BeautifulSoup(response.content, "html.parser")
            if not verification(response.url, soup.get_text(strip=True)):
                return remember_journal(journal_record(value, soup))

    from playwright.sync_api import sync_playwright
    with sync_playwright() as pw:
        browser = Browser(pw)
        try:
            if action == "search":
                result = browser.search(value, int(arg))
            elif action == "download":
                result = browser.download(json.loads(value), Path(arg))
            else:
                journal = JOURNAL.fullmatch(value)
                page = browser.open(url, ".paperDetail_tt" if journal else KNS_HEADING)
                soup = BeautifulSoup(page.content(), "html.parser")
                result = remember_journal(journal_record(value, soup)) if journal else kns_record(value, soup)
            browser.save()
            return result
        finally:
            browser.browser.close()


if __name__ == "__main__":
    try:
        print(json.dumps(main(*sys.argv[1:])))
    except ModuleNotFoundError as exc:
        stop(f"缺少 {exc.name}，请使用 nix develop .#cnki。", 4)
    except Exception as exc:
        # Browser exceptions can include signed links and session information.
        stop(f"{type(exc).__name__}，请检查网络、图形桌面和 Playwright 环境。")
