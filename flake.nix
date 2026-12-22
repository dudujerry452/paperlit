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
          # Patchright is a patched Playwright driver used only by the real
          # Chrome PDF verifier. Keep the wheel pinned; it bundles its own
          # Node driver, so system Chrome is still supplied by chrome_path.
          patchright = pkgs.python3.pkgs.buildPythonPackage {
            pname = "patchright";
            version = "1.64.4";
            format = "wheel";
            src = pkgs.fetchurl {
              url = "https://files.pythonhosted.org/packages/3f/66/7b5e5a2098dca0f10cfd5313c7bc6ecd95890661cdd1bd033a5186b2d42f/patchright-1.64.4-py3-none-manylinux1_x86_64.whl";
              hash = "sha256-pYCu4W6J7yVSxn6POIu68bfTG0tRIRodS1hDArn+tp8=";
            };
            propagatedBuildInputs = with pkgs.python3.pkgs; [ pyee greenlet ];
            nativeBuildInputs = [ pkgs.autoPatchelfHook ];
            buildInputs = [ pkgs.stdenv.cc.cc.lib ];
            postInstall = ''
              chmod +x "$out/${pkgs.python3.sitePackages}/patchright/driver/node"
            '';
            dontCheckRuntimeDeps = true;
          };
          python = pkgs.python3.withPackages (ps: with ps; [
            patchright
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
            patchright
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
