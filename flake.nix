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
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs { inherit system; };
        bconPackage = pkgs.callPackage ./nix/bcon.nix {
          bconSrc = self;
        };
      in
      {
        packages = {
          default = bconPackage;
          bcon = bconPackage;
        };

        nixosModules.bcon = import ./nix/bcon-module.nix;

        devShells.default = pkgs.mkShell {
          nativeBuildInputs = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            pkg-config
            cmake
            rustPlatform.bindgenHook
          ];

          buildInputs = with pkgs; [
            mesa
            libGL
            libdrm
            libinput
            libxkbcommon
            seatd
            wayland
            dbus
            systemd
            fontconfig
            freetype
            libgbm
            libglvnd
          ];

          NIX_LDFLAGS = [
            "--push-state"
            "--no-as-needed"
            "-lEGL"
            "-lGLESv2"
            "--pop-state"
          ];
        };
      }
    );
}
