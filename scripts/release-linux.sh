#!/usr/bin/env bash
# Build an x86_64 Linux release with the runtime resources, but without model weights.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'Requires x86_64 Linux' >&2; exit 1; }
[[ -z $(git status --porcelain) ]] || { echo 'Commit changes before packaging' >&2; exit 1; }
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["package"]["version"])')
name="paperlit-v${version}-x86_64-unknown-linux-gnu"
out=$(realpath -m "${1:-target/dist}")
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
root="$stage/$name"
share="$root/share/paperlit"
mkdir -p "$root/bin" "$share/skill"
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
cargo build --locked --release --jobs "${CARGO_BUILD_JOBS:-5}"
bin="$root/bin/paperlit"
install -m755 "${CARGO_TARGET_DIR:-target}/release/paperlit" "$bin"
[[ $("$bin" --version) == "paperlit $version" ]]
# The build host may be NixOS. Distribute a normal glibc ELF; Nix consumers
# will patch the interpreter and library search path for their own store.
patchelf --set-rpath '' "$bin"
patchelf --remove-rpath "$bin"
patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 "$bin"
# nix develop adds $PWD/outputs/out/lib to RPATH. Check the exact file shipped.
if grep -aFq "$HOME/" "$bin"; then
  echo "Refusing to ship a binary containing a build-home path" >&2
  exit 1
fi
git archive HEAD -- scripts/pdf2md.py scripts/pdf_native scripts/setup-pdf.py scripts/browser_guard.py scripts/pdf_fetch.py model/model.json model/LICENSE \
  vendor/markitdown/src vendor/markitdown/LICENSE vendor/markitdown/ThirdPartyNotices.md \
  LICENSE-OpenResearch README.md | tar -x -C "$share"
git archive HEAD:.pi/skills paperlit | tar -x -C "$share/skill"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct)" \
    -C "$stage" -cf - "$name" | gzip -n > "$out/$name.tar.gz"
(cd "$out" && sha256sum "$name.tar.gz" | tee "$name.tar.gz.sha256")
