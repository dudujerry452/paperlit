"""Prepare optional PDFium and KaTeX assets in the checkout, never in site-packages."""
import base64
import hashlib
import io
import platform
import subprocess
import tarfile
import tempfile
import zipfile
from pathlib import Path

TARGET = Path(__file__).resolve().parents[1] / "target/pdf-deps"
WHEEL = ("https://files.pythonhosted.org/packages/ff/49/a640b288a48dab1752281dd9b72c0679fccea107874e80a65a606b00efa9/"
         "pypdfium2-5.6.0-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl")
KATEX = "https://registry.npmjs.org/katex/-/katex-0.16.22.tgz"


def fetch(url, digest):
    blob = subprocess.check_output(["curl", "-fsSL", "--max-time", "45", "--max-filesize", "5000000", url])
    if hashlib.new('sha256' if len(digest) == 64 else 'sha512', blob).hexdigest() != digest:
        raise ValueError(f"Digest mismatch: {url}")
    return io.BytesIO(blob)


def main():
    if TARGET.exists():
        raise SystemExit(f"Not overwriting {TARGET}")
    if (platform.system(), platform.machine()) != ("Linux", "x86_64"):
        raise SystemExit("Use a Python environment with pypdfium2 and Pillow on this platform.")
    TARGET.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=TARGET.parent) as tmp:
        deps = Path(tmp) / "pdf-deps"
        with zipfile.ZipFile(fetch(WHEEL, "515be355222cc57ae9e62cd5c7c350b8e0c863efc539f80c7d75e2811ba45cb6")) as wheel:
            wheel.extractall(deps)
        with tarfile.open(fileobj=fetch(KATEX, base64.b64decode("XCHRdUw4lf3SKBaJe4EvgqIuWwkPSo9XoeO8GjQW94Bp7TWv9hNhzZjZ+OH9yf1UmLygb7DIT5GSFQiyt16zYg==").hex()), mode="r:gz") as tar:
            for name, dest in [("dist/katex.min.js", "katex.js"), ("LICENSE", "katex.LICENSE")]:
                (deps / dest).write_bytes(tar.extractfile("package/" + name).read())
        deps.rename(TARGET)
    print(TARGET)


if __name__ == "__main__":
    main()
