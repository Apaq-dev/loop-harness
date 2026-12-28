{
  description = "Loop Harness - agentic software-dev loop desktop app";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, rust-overlay, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs { inherit system overlays; };

        # Pinned stable Rust toolchain (edition 2024 needs >= 1.85).
        # The Windows target std is included so the cfg(windows) Rust can be
        # cross `cargo check`ed from here. Note: dependencies that build C
        # (e.g. `ring` via reqwest) still can't cross-compile from macOS in the
        # nix cc-wrapper — those build natively on the Windows CI runner.
        rustToolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [ "rust-src" "rust-analyzer" "clippy" "rustfmt" ];
          targets = [ "x86_64-pc-windows-msvc" ];
        };

        # Tauri system libraries (Linux only; macOS uses the system WebKit).
        linuxDeps = with pkgs; [
          webkitgtk_4_1
          gtk3
          libsoup_3
          librsvg
          openssl
          glib
          cairo
          pango
          gdk-pixbuf
          atk
        ];

        darwinDeps = with pkgs; [ libiconv ];
      in
      {
        devShells.default = pkgs.mkShell {
          nativeBuildInputs = [ pkgs.pkg-config ];

          buildInputs = [
            rustToolchain
            pkgs.nodejs_22
          ]
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux linuxDeps
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin darwinDeps;

          shellHook = ''
            echo "loop-harness dev shell · $(rustc --version) · node $(node --version)"
          '';
        };
      });
}
