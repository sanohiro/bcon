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
      perSystem =
        flake-utils.lib.eachSystem
          (builtins.filter (system: builtins.match ".*-linux" system != null) flake-utils.lib.allSystems)
          (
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

              checks.default = bconPackage;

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
      nixosModules = {
        default = import ./nix/bcon-module.nix;
        bcon = import ./nix/bcon-module.nix;
      };
    };
}
