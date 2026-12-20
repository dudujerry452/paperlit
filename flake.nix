{
  description = "paperlit — local-first literature asset manager (dev environment)";

  inputs = {
    # Standard upstream input.  flake.lock pins the exact nixpkgs snapshot;
    # on this host that snapshot is already present in the Nix store.
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      eachSystem = f:
        nixpkgs.lib.genAttrs systems (system:
          f (import nixpkgs { inherit system; }));
    in
    {
      devShells = eachSystem (pkgs:
        let
          python = pkgs.python3.withPackages (ps: with ps; [
            pillow
            pdfminer-six
            magika
            markdownify
            beautifulsoup4
            defusedxml
            requests
            charset-normalizer
          ]);
          shell = pkgs.mkShell {
            packages = [
              pkgs.rustc
              pkgs.cargo
              pkgs.clippy
              pkgs.rustfmt
              pkgs.gcc
              pkgs.pkg-config
              pkgs.sqlite
              pkgs.onnxruntime
              pkgs.curl
              pkgs.nodejs
              python
            ];

            # libsqlite3-sys is built from the bundled amalgamation and needs a
            # working C toolchain (`cc`) at build time.
            RUST_BACKTRACE = "1";

            # Rust `ort` loads the Nix ONNX Runtime dynamically.
            ORT_DYLIB_PATH = "${pkgs.onnxruntime}/lib/libonnxruntime.so";
            PAPERLIT_PDF2MD = "${self}/scripts/pdf2md.py";
            PAPERLIT_PYTHON = "${python}/bin/python3";

            shellHook = ''
              export PAPERLIT_PDF_DEPS="$PWD/target/pdf-deps"
              {
                echo "paperlit dev shell — $(rustc --version)"
                echo "  cargo test"
                echo "  cargo clippy --all-targets"
                echo "  cargo run -- ingest --dry-run"
                echo "  model dir: ~/shared/paperlit/models/multilingual-e5-base/2026-11-25"
              } >&2
            '';
          };
          cnkiPython = pkgs.python3.withPackages (ps: [
            ps.beautifulsoup4 ps.requests ps.playwright ps.pdfminer-six
          ]);
        in {
          default = shell;
        } // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
          cnki = shell.overrideAttrs (_: {
            PAPERLIT_CNKI_PYTHON = "${cnkiPython}/bin/python3";
            PLAYWRIGHT_BROWSERS_PATH = pkgs.playwright-driver.browsers-chromium;
            PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD = "1";
          });
        });

      formatter = eachSystem (pkgs: pkgs.nixpkgs-fmt);
    };
}
