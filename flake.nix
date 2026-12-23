{
  description = "nsyte - publish your site to nostr and blossom servers";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    nixpkgs-darwin.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";
  };

  outputs =
    {
      self,
      nixpkgs,
      nixpkgs-darwin,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f system (
            import (if system == "x86_64-darwin" then nixpkgs-darwin else nixpkgs) {
              inherit system;
            }
          )
        );

      # Keep the Rust package independent of the Deno runtime and its npm cache.
      src = nixpkgs.lib.fileset.toSource {
        root = ./.;
        fileset = nixpkgs.lib.fileset.unions [
          ./deno.json
          ./Cargo.toml
          ./Cargo.lock
          ./rust
          ./src/schemas
          ./tests
          ./LICENSE
        ];
      };
    in
    {
      packages = forAllSystems (
        _system: pkgs:
        import ./nix/package.nix {
          inherit pkgs src;
          version = (builtins.fromJSON (builtins.readFile ./deno.json)).version;
        }
      );

      apps = forAllSystems (
        system: _pkgs: {
          default = {
            type = "app";
            program = "${self.packages.${system}.default}/bin/nsyte";
            meta.description = "Run nsyte";
          };
        }
      );

      devShells = forAllSystems (
        _system: pkgs: {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              deno
            ];

            shellHook = ''
              echo "nsyte dev shell"
              echo "  cargo run --locked -- --help"
              echo "  nix build .#nsyte"
            '';
          };
        }
      );

      checks = forAllSystems (
        system: _pkgs: {
          package = self.packages.${system}.default;
        }
      );
    };
}
