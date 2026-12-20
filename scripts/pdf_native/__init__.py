"""Convert native PDF text and geometry to Markdown without a model or network."""
import json
import re
import shutil
import subprocess
from pathlib import Path

from .extract import extract, pdf
from .formulas import native, valid
from .layout import parse


def figures(page, number, boxes, blocks, directory):
    if not boxes:
        return
    from PIL import ImageChops

    bitmap = page.render(scale=2)
    image = bitmap.to_pil()
    for token, (label, left, right, top) in boxes.items():
        i = blocks.index(token)
        blocks[i] = ""
        box = (left, page.get_height() * .081, right, top - 3)
        tile = image.crop(tuple(round(x * 2) for x in box))
        area = ImageChops.invert(tile.convert("L")).getbbox()
        if area and area[3] - area[1] >= 90:
            path = directory / f"page-{number}-figure-{label}-{i}.png"
            tile.crop(area).save(path)
            blocks[i] = f"![Figure {label}]({directory.name}/{path.name})"


def check(formulas, deps):
    # KaTeX is optional. Never execute PDF text as code or pass it via argv.
    node = shutil.which("node")
    katex = deps / "katex.js"
    if not formulas or not node or not katex.is_file():
        return [None] * len(formulas)
    result = subprocess.run(
        [node, str(Path(__file__).with_name("render.js")), str(katex.resolve())],
        input=json.dumps(formulas), text=True, capture_output=True, check=True, timeout=30,
    )
    return json.loads(result.stdout)


def convert(path, assets, deps):
    pages, formulas = [], []
    if assets:
        try:
            import PIL.ImageChops
        except ImportError:
            assets = None
    with pdf.PdfDocument(str(path)) as doc:
        for n in range(1, len(doc) + 1):
            page = doc[n - 1]
            try:
                data = extract(page)
                boxes = {} if assets else None
                blocks, groups, size = parse(data, boxes)
                figures(page, n, boxes, blocks, assets)
                marks = []
                for group in groups:
                    value, issues = native(group, data["bars"], size)
                    if group["number"]:
                        value += r"\tag{" + group["number"] + "}"
                    marks.append((len(formulas), issues))
                    formulas.append(value)
                pages.append((blocks, marks))
            finally:
                page.close()

    errors = check(formulas, deps)
    lines = []
    title_seen = False
    for n, (blocks, marks) in enumerate(pages, 1):
        lines.append(f"## Page {n}")
        for block in blocks:
            hit = re.fullmatch(r"@@eq(\d+)@@", block)
            if not hit:
                if block.startswith("# "):
                    if title_seen or n != 1:
                        block = block[2:]
                    title_seen = True
                if block:
                    lines.append(block.replace("\xad", ""))
                continue
            i = int(hit[1])
            idx, issues = marks[i]
            value = formulas[idx]
            if errors[idx] or not valid(value):
                # Preserve the editable source even when it cannot be typeset.
                lines.append("    " + value.replace("\n", "\n    "))
                issues = ["syntax"]
            else:
                lines.append("$$\n" + value + "\n$$")
            if issues:
                lines.append(f"> 公式待核对 · PDF 第 {n} 页，第 {i + 1} 式")
    return "\n\n".join(lines) + "\n"
