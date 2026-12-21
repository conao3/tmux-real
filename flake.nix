{
  description = "tmux-real";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachSystem [ "x86_64-linux" "aarch64-darwin" ] (system:
      let
        pkgs = import nixpkgs { inherit system; };
      in
      {
        packages.default = pkgs.rustPlatform.buildRustPackage {
          pname = "tmux-real";
          version = "0.1.0";
          src = ./.;
          nativeCheckInputs = [ pkgs.tmux ];
          # tmux needs a UTF-8 locale to print pane metadata in the sandbox.
          preCheck = "export LC_ALL=C.UTF-8";
          cargoLock = {
            lockFile = ./Cargo.lock;
          };
        };

        devShells.default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            clippy
            gh
            rust-analyzer
            rustc
            rustfmt
            tmux
          ];
        };
      });
}

