# Vendored: MarkItDown

- Upstream: https://github.com/microsoft/markitdown
- Version: v0.1.4
- Source tarball: https://codeload.github.com/microsoft/markitdown/tar.gz/refs/tags/v0.1.4
- Tarball SHA-256: fc3201f1cbc7438dff7861104cd3b6328ac298ee94e518ac844cb32192d2ef4b
- License: MIT (see `LICENSE`)
- Vendored path: `vendor/markitdown/` (copy of upstream `packages/markitdown`)
- Local modifications: `PdfConverter` now emits `## Page N` markers so chunks can cite a page; otherwise unchanged.
- Vendored on: 2026-11-21
- Why: pin the document-to-Markdown conversion logic inside the project; avoid runtime
  dependency drift and keep the converter patchable.
