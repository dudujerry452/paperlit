#!/usr/bin/env python3
"""PDF -> Markdown helper for paperlit.

Uses the vendored MarkItDown v0.1.4 whose PdfConverter is patched to emit
``## Page N`` markers.  Only PDF dependencies are needed; the helper never
touches the network and writes nothing except stdout.
"""

from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "vendor" / "markitdown" / "src"))

from markitdown import MarkItDown  # noqa: E402


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: pdf2md.py <input.pdf>", file=sys.stderr)
        return 2
    try:
        result = MarkItDown().convert(sys.argv[1])
    except Exception as exc:  # pragma: no cover - reported to Rust
        print(f"pdf2md: {exc}", file=sys.stderr)
        return 1
    sys.stdout.write(result.text_content)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
