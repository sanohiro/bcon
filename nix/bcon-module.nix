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

  dm = config.services.displayManager;
  xdm = config.services.xserver.displayManager;

  # greetd's terminal.vt is TOML: upstream also allows "next"/"current"
  greetdVT = config.services.greetd.settings.terminal.vt or 1;

  # option only exists on newer nixpkgs
  plmEnabled = lib.attrByPath [
    "services"
    "displayManager"
    "plasma-login-manager"
    "enable"
  ] false config;

  # DMs whose VT is fixed and visible at eval time
  pinnedVTs =
    lib.optional (config.services.greetd.enable && lib.isInt greetdVT) {
      name = "greetd";
      vt = greetdVT;
    }
    ++ lib.optional dm.gdm.enable {
      name = "gdm greeter";
      vt = 1;
    }
    ++ lib.optional xdm.lightdm.enable {
      name = "lightdm minimum-vt";
      vt = 1;
    }
    ++ lib.optional dm.ly.enable {
      name = "ly";
      vt = lib.toInt (toString (dm.ly.settings.x_vt or 1));
    }
    ++ lib.optional dm.lemurs.enable {
      name = "lemurs";
      vt = lib.toInt (toString (dm.lemurs.settings.tty or 1));
    };

  collisions = lib.filter (e: lib.elem e.vt vtNumbers) pinnedVTs;

  # DMs that pick a free VT at runtime - only the runtime guard can catch these
  dynamicDMs =
    lib.optional dm.sddm.enable "sddm"
    ++ lib.optional plmEnabled "plasma-login-manager"
    ++ lib.optional dm.gdm.enable "gdm (user session)"
    ++ lib.optional xdm.lightdm.enable "lightdm (above minimum-vt)"
    ++ lib.optional (
      config.services.greetd.enable && !lib.isInt greetdVT
    ) "greetd (vt = ${toString greetdVT})";

  # Never hang up / deallocate a VT that a display manager might own
  politeVT = cfg.guardVTs && dm.enable;

  vtGuard = pkgs.writeShellApplication {
    name = "bcon-vt-guard";
    runtimeInputs = [ config.systemd.package ];
    text = ''
      vt="''${1#tty}"

      # dont block bcon if logind is not reachable
      loginctl list-sessions --no-legend >/dev/null 2>&1 || exit 0

      while read -r line; do
        id="''${line%% *}"
        [ -n "$id" ] || continue
        vtnr=$(loginctl show-session "$id" -p VTNr --value 2>/dev/null || true)
        [ "$vtnr" = "$vt" ] || continue
        type=$(loginctl show-session "$id" -p Type --value 2>/dev/null || true)
        class=$(loginctl show-session "$id" -p Class --value 2>/dev/null || true)
        case "$type:$class" in
          x11:*|wayland:*|mir:*|*:greeter)
            echo "bcon: $1 is owned by session $id ($type/$class), not starting" >&2
            exit 1
            ;;
        esac
      done < <(loginctl list-sessions --no-legend)

      exit 0
    '';
  };

  # bcon dlopens EGL/GLES at runtime
  graphicsLibs = lib.makeLibraryPath [
    pkgs.libglvnd
    pkgs.mesa
    pkgs.libGL
  ];

  im = config.i18n.inputMethod;

  bconBasePackage = pkgs.callPackage ./bcon.nix { };

  bconDefaultPackage =
    if im.enable && im.type == "fcitx5" then
      bconBasePackage.overrideAttrs (old: {
        postPatch = (old.postPatch or "") + ''
          substituteInPlace src/input/start-user-ime.sh \
            --replace-fail '/usr/share/fcitx5/addon' \
              '${im.package}/share/fcitx5/addon'
        '';
      })
    else
      bconBasePackage;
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
        excluding logind's ReserveVT.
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

    guardVTs = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Back off instead of fighting for a VT. Refuse to start when logind
        already has a graphical session or greeter on the target VT, and stop
        hanging up / disallocating VTs that a display manager may own.
        Start manually (`systemctl start bcon@ttyN`) once the VT is free again.
      '';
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
          assertion = collisions == [ ];
          message =
            "programs.bcon.ttys claims VTs owned by a display manager: "
            + lib.concatMapStringsSep ", " (e: "tty${toString e.vt} (${e.name})") collisions
            + ". Use other VTs, or disable that display manager.";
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

      warnings =
        lib.optional (cfg.guardVTs && dynamicDMs != [ ]) (
          "programs.bcon: "
          + lib.concatStringsSep ", " dynamicDMs
          + " pick a free VT at runtime and may land on "
          + lib.concatStringsSep ", " activeTtys
          + "; bcon@ will skip those VTs while they are in use."
        )
        ++ lib.optional (xdm.startx.enable || xdm.sx.enable) (
          "programs.bcon: startx/sx run X on the VT they are launched from, or on an explicit vtN. "
          + "Launching them with vtN targeting "
          + lib.concatStringsSep ", " activeTtys
          + " will fight bcon for that VT."
        )
        ++ lib.optional (dm.sddm.enable && lib.elem 1 vtNumbers) (
          "programs.bcon: sddm insists on tty1 in some configurations and will restart-loop "
          + "if bcon holds it; prefer tty2+ when sddm is enabled."
        );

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
            "systemd-logind.service"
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

            ExecCondition = mkIf cfg.guardVTs "${lib.getExe vtGuard} %I";

            TTYPath = "/dev/%I";
            TTYReset = !politeVT;
            TTYVHangup = !politeVT;
            TTYVTDisallocate = !politeVT;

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

    (mkIf cfg.guardVTs {
      systemd.services =
        let
          bconUnits = map (tty: "bcon@${tty}.service") activeTtys;
        in
        {
          # real unit: gdm/sddm/lightdm/ly/lemurs (and custom execCmd DMs)
          display-manager = mkIf (dm.generic.enable || dm.generic.execCmd != null) {
            after = bconUnits;
          };
          # alias only DMs: order the unit that actually exists
          greetd = mkIf config.services.greetd.enable { after = bconUnits; };
          plasmalogin = mkIf plmEnabled { after = bconUnits; };
        };
    })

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
