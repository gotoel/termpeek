{
  description = "Termpeek: SSH client (Tauri 2 + Rust + React)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    demoshot = {
      url = "github:gotoel/demoshot";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, demoshot }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f system nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAll (system: pkgs: rec {
        # The built web frontend (frontend/dist). Runs against the in-browser
        # mock backend when opened in a plain browser, which is what the
        # Stage 1 demo scenes record. After changing frontend/package-lock.json
        # set npmDepsHash to pkgs.lib.fakeHash and copy the hash from the error.
        frontend = pkgs.buildNpmPackage {
          pname = "termpeek-frontend";
          version = "0.1.1";
          src = ./frontend;
          npmDepsHash = "sha256-wK+xgI3h6YsPv5wHKHfZSuKAofFAJsRUij33BS4W6jY=";
          installPhase = ''
            runHook preInstall
            cp -r dist $out
            runHook postInstall
          '';
        };
        default = frontend;
      });

      # Dev shell: same packages as shell.nix (kept for non-flake users).
      devShells = forAll (system: pkgs: {
        default = pkgs.mkShell {
          nativeBuildInputs = with pkgs; [ pkg-config cargo rustc rustfmt clippy cargo-tauri nodejs cargo-deny cargo-audit ];
          buildInputs = with pkgs; [ openssl dbus glib gtk3 libsoup_3 webkitgtk_4_1 librsvg ];
          shellHook = ''
            export WEBKIT_DISABLE_DMABUF_RENDERER=1
          '';
        };
      });

      apps = forAll (system: pkgs: {
        # Not a full Nix build of the Tauri app (too heavy for now): runs the
        # binary built beforehand with `nix develop -c cargo build -p termpeek-app`
        # (or `cargo tauri build`), inside the dev shell so WebKitGTK is found.
        termpeek = {
          type = "app";
          program = toString (pkgs.writeShellScript "termpeek" ''
            bin=""
            for c in target/release/termpeek target/debug/termpeek-app; do
              [ -x "$c" ] && bin="$c" && break
            done
            [ -n "$bin" ] || { echo "no built binary in target/; run from the repo root after: nix develop -c cargo build -p termpeek-app" >&2; exit 1; }
            export WEBKIT_DISABLE_DMABUF_RENDERER=1
            exec nix develop ${self} -c "$bin" "$@"
          '');
        };

        # `nix run .#media -- [--check] [--out DIR] [scene ...]`, from the repo root.
        # Serves the Nix-built frontend; see docs/demo/scenes.sh.
        media = {
          type = "app";
          program = toString (pkgs.writeShellScript "media" ''
            export TERMPEEK_DIST=${self.packages.${system}.frontend}
            exec ${demoshot.packages.${system}.default.override {
              extraPackages = [ pkgs.python3 pkgs.firefox ];
            }}/bin/demoshot --out docs/media docs/demo/scenes.sh "$@"
          '');
        };
        # Same, but serves frontend/dist from the working tree (`npm run build` in
        # frontend/ first) instead of the Nix-built frontend: faster while iterating.
        media-dev = {
          type = "app";
          program = toString (pkgs.writeShellScript "media-dev" ''
            exec ${demoshot.packages.${system}.default.override {
              extraPackages = [ pkgs.python3 pkgs.firefox ];
            }}/bin/demoshot --out docs/media docs/demo/scenes.sh "$@"
          '');
        };
        default = self.apps.${system}.media;
      });
    };
}
