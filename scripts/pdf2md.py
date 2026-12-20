#!/usr/bin/env python3
"""Offline paperlit PDF helper: PDFium first, vendored MarkItDown as fallback."""
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEPS = Path(os.environ.get("PAPERLIT_PDF_DEPS", ROOT / "target/pdf-deps"))


def main():
    if len(sys.argv) != 2:
        print("usage: pdf2md.py <input.pdf>", file=sys.stderr)
        return 2
    path = Path(sys.argv[1]).resolve(strict=True)
    assets = os.environ.get("PAPERLIT_PDF_ASSETS")
    sys.path.insert(0, str(DEPS))
    try:
        from pdf_native import convert
        text = convert(path, Path(assets) if assets else None, DEPS)
    except Exception as error:
        print(f"PDFium: {error}; trying MarkItDown", file=sys.stderr)
        sys.path.insert(0, str(ROOT / "vendor/markitdown/src"))
        try:
            from markitdown import MarkItDown
            text = MarkItDown().convert(str(path)).text_content
        except Exception as fallback:
            print(f"MarkItDown: {fallback}", file=sys.stderr)
            return 1
    sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
