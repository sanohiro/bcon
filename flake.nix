{
  description = "bcon - GPU-accelerated terminal emulator for Linux console";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
    }:
    let
      perSystem = flake-utils.lib.eachDefaultSystem (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
          bconPackage = pkgs.callPackage ./nix/bcon.nix { };
        in
        {
          packages = {
            default = bconPackage;
            bcon = bconPackage;
          };

          devShells.default = pkgs.mkShell {
            inputsFrom = [ bconPackage ];
            nativeBuildInputs = with pkgs; [
              cargo
              rustc
              clippy
              rustfmt
            ];
            NIX_LDFLAGS = bconPackage.NIX_LDFLAGS;
          };
        }
      );
    in
    perSystem
    // {
      nixosModules.bcon = import ./nix/bcon-module.nix;
    };
}
