# Dev shell for NixOS / Nix users. Usage: nix-shell --run "cargo test -p termpeek-core"
{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ pkg-config cargo rustc rustfmt clippy cargo-tauri nodejs cargo-deny cargo-audit ];
  buildInputs = with pkgs; [ openssl dbus glib gtk3 libsoup_3 webkitgtk_4_1 librsvg ];
  shellHook = ''
    export WEBKIT_DISABLE_DMABUF_RENDERER=1
  '';
}
