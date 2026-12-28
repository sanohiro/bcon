{
  lib,
  rustPlatform,
  pkg-config,
  cmake,
  mesa,
  libGL,
  libdrm,
  libinput,
  libxkbcommon,
  seatd,
  wayland,
  dbus,
  systemd,
  fontconfig,
  freetype,
  libgbm,
  libglvnd,
  shadow,
}:

rustPlatform.buildRustPackage rec {
  pname = "bcon";
  version = "1.12.0";

  src = ../.;

  cargoLock = {
    lockFile = "${src}/Cargo.lock";
    # Let nix fetch and git create deps in lockfile without having to add hashes for each
    allowBuiltinFetchGit = true;
  };

  postPatch = ''
    substituteInPlace src/terminal/pty.rs src/terminal/pty/session.rs \
      --replace-fail "/bin/login" "${lib.getExe' shadow "login"}"
  '';

  nativeBuildInputs = [
    pkg-config
    cmake
    rustPlatform.bindgenHook
  ];

  buildInputs = [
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

  doCheck = true;
  cargoTestFlags = [
    "--locked"
    "--"
    "--skip"
    "requires_pty_"
  ];

  meta = {
    description = "GPU-accelerated terminal emulator for the Linux console";
    homepage = "https://github.com/sanohiro/bcon";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
    mainProgram = "bcon";
  };
}
