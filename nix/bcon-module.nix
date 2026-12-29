{
  config,
  lib,
  pkgs,
  ...
}:

let
  inherit (lib)
    genAttrs
    literalExpression
    mkDefault
    mkEnableOption
    mkIf
    mkMerge
    mkOption
    types
    ;

  cfg = config.programs.bcon;

  tomlFormat = pkgs.formats.toml { };
  configFile = tomlFormat.generate "bcon-config.toml" cfg.settings;

  autoVTs =
    let
      n = lib.toInt (toString (config.services.logind.settings.Login.NAutoVTs or 6));
    in
    if n > 15 then 15 else n;

  reserveVT = lib.toInt (toString (config.services.logind.settings.Login.ReserveVT or 6));

  activeTtys =
    if cfg.ttys == "all" then
      map (n: "tty${toString n}") (lib.filter (n: n != reserveVT) (lib.range 1 autoVTs))
    else
      lib.unique cfg.ttys;

  vtNumbers = map (t: lib.toInt (lib.removePrefix "tty" t)) activeTtys;

  # bcon dlopens EGL/GLES at runtime
  graphicsLibs = lib.makeLibraryPath [
    pkgs.libglvnd
    pkgs.mesa
    pkgs.libGL
  ];

  im = config.i18n.inputMethod;

  # Mozc and other addons load only through the configured fcitx5 wrapper.
  bconDefaultPackage = pkgs.callPackage ./bcon.nix {
    imePackage = if im.enable && im.type == "fcitx5" then im.package else null;
  };
in
{
  options.programs.bcon = {
    enable = mkEnableOption "bcon, a GPU-accelerated terminal emulator for the Linux console";

    package = mkOption {
      type = types.package;
      default = bconDefaultPackage;
      description = "The bcon package to run.";
    };

    ttys = mkOption {
      type = types.either (types.enum [ "all" ]) (types.listOf (types.strMatching "tty[0-9]+"));
      default = [ "tty2" ];
      example = [
        "tty2"
        "tty3"
      ];
      description = ''
        Virtual terminals bcon takes over. Either a list of tty names, or
        `"all"` for tty1 (inclusive) up to logind's `NAutoVTs` (6 by default)
        excluding logind's ReserveVT. Choose VTs that your display manager
        and desktop session do not use.
      '';
    };

    settings = mkOption {
      type = tomlFormat.type;
      default = { };
      example = literalExpression ''
        {
          font = {
            main = "JetBrainsMono Nerd Font Mono";
            emoji = "Noto Color Emoji";
            size = 18.0;
          };
          terminal.scrollback_lines = 20000;
        }
      '';
      description = ''
        Contents of `/etc/bcon/config.toml`
        See <https://github.com/sanohiro/bcon/blob/main/docs/configuration.md>
        for the available keys.
      '';
    };

    logLevel = mkOption {
      type = types.str;
      default = "info";
      example = "debug";
      description = "Value of `RUST_LOG` for the bcon services.";
    };

    extraEnvironment = mkOption {
      type = types.attrsOf types.str;
      default = { };
      example = {
        BCON_BACKEND = "vt";
      };
      description = "Extra environment variables for the bcon services. Merged over the module's defaults.";
    };

    polkitPowerRules = mkEnableOption ''
      a polkit rule letting members of `wheel` reboot, power off and inhibit
      the lid switch from a bcon session.
      Note that this rule applies to any session of a wheel user, including SSH
    '';

    disableBluezSeatMonitoring = mkEnableOption ''
      disabling WirePlumber's Bluetooth seat monitoring so Bluetooth audio
      keeps working from a bcon session
    '';
  };

  config = mkIf cfg.enable (mkMerge [
    {
      assertions = [
        {
          assertion = activeTtys != [ ];
          message = "programs.bcon.ttys must list at least one tty (or be \"all\").";
        }
        {
          assertion = !(lib.elem 0 vtNumbers);
          message = "programs.bcon.ttys: tty0 is not a real VT, use tty1 and up.";
        }
        {
          assertion = !(lib.elem reserveVT vtNumbers);
          message =
            "programs.bcon.ttys claims tty${toString reserveVT}, which logind reserves for an "
            + "always-available autovt login (ReserveVT). Drop it from ttys, or point "
            + "services.logind.settings.Login.ReserveVT at a VT outside bcon's set "
            + "(or 0 to disable it and rely on bcon-fallback@).";
        }
      ];

      environment.systemPackages = [ cfg.package ];

      environment.etc = mkIf (cfg.settings != { }) {
        "bcon/config.toml".source = configFile;
      };

      # bcon needs GPU/EGL access
      hardware.graphics.enable = mkDefault true;

      systemd.services = {
        "bcon-recovery@" =
          let
            systemctl = lib.getExe' config.systemd.package "systemctl";
          in
          {
            description = "Restore a plain login on %I after repeated bcon failures";
            after = [ "bcon@%i.service" ];
            unitConfig.ConditionPathExists = "/dev/%I";
            restartIfChanged = false;
            serviceConfig = {
              Type = "oneshot";
              ExecCondition = "${systemctl} is-failed --quiet bcon@%i.service";
              ExecStart = "${systemctl} --no-block --job-mode=fail start bcon-fallback@%i.service";
            };
          };
        # Use: `systemctl reset-failed bcon@ttyN && systemctl start bcon@ttyN` to try to get bcon back
        "bcon-fallback@" = {
          description = "Emergency agetty login on %I (bcon recovery)";
          after = [
            "bcon@%i.service"
            "systemd-user-sessions.service"
            "systemd-vconsole-setup.service"
          ];
          before = [ "getty.target" ];
          conflicts = [
            "bcon@%i.service"
            "rescue.service"
          ];
          unitConfig.ConditionPathExists = "/dev/%I";
          startLimitIntervalSec = 0; # the emergency console must never rate limit itself away
          restartIfChanged = false;
          serviceConfig = {
            Type = "idle";
            ExecStart =
              "${lib.getExe' pkgs.util-linux "agetty"} "
              + "--login-program ${lib.getExe' pkgs.shadow "login"} "
              + "--noclear --keep-baud %I 115200,38400,9600 linux";
            Restart = "always";
            RestartSec = 0;
            UtmpIdentifier = "%I";
            StandardInput = "tty";
            StandardOutput = "tty";
            StandardError = "journal";
            TTYPath = "/dev/%I";
            TTYReset = true;
            TTYVHangup = true;
            TTYVTDisallocate = true;
            IgnoreSIGPIPE = false;
            SendSIGHUP = true;
          };
        };
        "bcon@" = {
          description = "bcon terminal emulator on %I";
          documentation = [ "https://github.com/sanohiro/bcon" ];

          path = [ pkgs.fontconfig ];

          after = [
            "systemd-user-sessions.service"
            "plymouth-quit-wait.service"
            "systemd-vconsole-setup.service"
            "rc-local.service"
            "getty-pre.target"
          ];
          before = [
            "getty@%i.service"
            "autovt@%i.service"
            "getty.target"
            "rescue.service"
            "bcon-fallback@%i.service"
          ];
          conflicts = [
            "getty@%i.service"
            "autovt@%i.service"
            "rescue.service"
            "bcon-fallback@%i.service"
          ];

          startLimitIntervalSec = 180;
          startLimitBurst = 3;

          onFailure = [ "bcon-recovery@%i.service" ];

          unitConfig = {
            ConditionPathExists = "/dev/%I";
            OnFailureJobMode = "fail";
          };

          environment = {
            BCON_BACKEND = "vt";
            # Act as a persistent login console: wait for a monitor before
            # claiming the VT and start a new login when the last one exits.
            BCON_LOGIN_CONSOLE = "1";
            RUST_LOG = cfg.logLevel;
            LD_LIBRARY_PATH = graphicsLibs;
          }
          // cfg.extraEnvironment;

          restartIfChanged = false;

          serviceConfig = {
            Type = "simple";
            ExecStart = lib.getExe cfg.package;
            WorkingDirectory = "/root";

            StandardInput = "tty";
            StandardOutput = "tty";
            StandardError = "journal";

            TTYPath = "/dev/%I";
            TTYReset = true;
            TTYVHangup = true;
            TTYVTDisallocate = true;

            Restart = "always";
            RestartSec = 5;

            LimitNOFILE = 65535;

            AmbientCapabilities = [ "CAP_SYS_TTY_CONFIG" ];
          };
        };
      }
      // genAttrs (map (tty: "getty@${tty}") activeTtys ++ map (tty: "autovt@${tty}") activeTtys) (_: {
        enable = false;
      });

      systemd.targets.multi-user.wants = map (tty: "bcon@${tty}.service") activeTtys;
    }

    (mkIf cfg.disableBluezSeatMonitoring {
      environment.etc."wireplumber/wireplumber.conf.d/51-disable-bluez-seat-monitoring.conf".text = ''
        wireplumber.profiles = {
          main = {
            monitor.bluez.seat-monitoring = disabled
          }
        }
      '';
    })

    (mkIf cfg.polkitPowerRules {
      security.polkit.extraConfig = ''
        polkit.addRule(function(action, subject) {
          var allowed = [
            "org.freedesktop.login1.reboot",
            "org.freedesktop.login1.reboot-multiple-sessions",
            "org.freedesktop.login1.power-off",
            "org.freedesktop.login1.power-off-multiple-sessions",
            "org.freedesktop.login1.inhibit-handle-lid-switch"
          ];
          if (subject.isInGroup("wheel") && allowed.indexOf(action.id) >= 0) {
            return polkit.Result.YES;
          }
        });
      '';
    })
  ]);
}
