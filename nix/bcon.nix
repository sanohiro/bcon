{
  cmake,
  coreutils,
  dbus,
  fontconfig,
  freetype,
  # fcitx5 with its addons, such as config.i18n.inputMethod.package.
  # The bare pkgs.fcitx5 cannot load Mozc.
  imePackage ? null,
  lib,
  libdrm,
  libgbm,
  libGL,
  libglvnd,
  libinput,
  libxkbcommon,
  mesa,
  pkg-config,
  rustPlatform,
  seatd,
  shadow,
  systemd,
  wayland,
}:

rustPlatform.buildRustPackage rec {
  pname = "bcon";
  version = (lib.importTOML ../Cargo.toml).package.version;

  src = ../.;

  cargoLock = {
    lockFile = "${src}/Cargo.lock";
    # Let nix fetch and git create deps in lockfile without having to add hashes for each
    allowBuiltinFetchGit = true;
  };

  postPatch = ''
    substituteInPlace src/terminal/pty.rs src/terminal/pty/session.rs \
      --replace-fail "/bin/login" "${lib.getExe' shadow "login"}"

    substituteInPlace src/input/ime.rs \
      --replace-fail '"/usr/local/bin:/usr/bin:/bin"' '"${
        lib.makeBinPath (
          lib.optional (imePackage != null) imePackage
          ++ [
            dbus
            coreutils
          ]
        )
      }"'
  ''
  + lib.optionalString (imePackage != null) ''
    substituteInPlace src/input/start-user-ime.sh \
      --replace-fail '/usr/share/fcitx5/addon' '${imePackage}/share/fcitx5/addon'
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
  cargoTestFlags = [ "--locked" ];
  checkFlags = [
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
