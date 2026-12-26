# NixOS module: installs Sendling with its desktop entry and icon and, when
# asked, lets nearby devices reach it through the firewall.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.sendling;
  manifest = (fromTOML (builtins.readFile ../istmo.toml)).app;
  name = cfg.package.meta.mainProgram;

  # The flake's package ships the binary alone; the launcher needs an entry
  # named after the app id, which Wayland matches the window's app id
  # against, and the icon it names.
  desktopItem = pkgs.makeDesktopItem {
    name = manifest.id;
    desktopName = manifest.name;
    genericName = "Quick Share";
    comment = "Send files to and from Android phones nearby";
    exec = "${name} %F";
    icon = manifest.id;
    categories = [
      "Network"
      "FileTransfer"
    ];
    # Other programs find its actions through this (src/actions.rs).
    implements = [ "io.github.app_actions.Provider1" ];
  };

  desktopPackage = pkgs.symlinkJoin {
    inherit (cfg.package) name meta;
    paths = [
      cfg.package
      desktopItem
    ];
    postBuild = ''
      install -Dm644 ${../. + "/${manifest.icon.desktop}"} \
        $out/share/icons/hicolor/1024x1024/apps/${manifest.id}.png
      install -Dm644 ${../linux + "/${manifest.id}.json"} \
        $out/share/app-actions/${manifest.id}.json
      install -Dm644 ${../linux + "/${manifest.id}.service"} \
        $out/share/dbus-1/services/${manifest.id}.service
      substituteInPlace $out/share/dbus-1/services/${manifest.id}.service \
        --replace-fail /opt/sendling/bin/sendling ${lib.getExe cfg.package}
    '';
  };
in
{
  options.programs.sendling = {
    enable = lib.mkEnableOption "Sendling, Quick Share compatible file sharing";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.sendling;
      defaultText = lib.literalExpression "sendling.packages.\${system}.sendling";
      description = "The Sendling package to install.";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Open the firewall for what Sendling listens on: mDNS (UDP 5353),
        through which nearby devices find it, and `port` over TCP, where
        they connect to send files.
      '';
    };

    port = lib.mkOption {
      type = lib.types.nullOr lib.types.port;
      default = null;
      example = 7251;
      description = ''
        The port the receiver listens on, set in Sendling's settings.
        The module does not set it: it only lets it through the firewall
        with `openFirewall`. `null`, like the app's default of 0, leaves
        it to the system, which picks a free port each time: no firewall
        rule can name it, so devices only reach it with the firewall off
        or opened by other means.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ desktopPackage ];
    environment.pathsToLink = [ "/share/app-actions" ];
    # D-Bus starts Sendling, in the tray, when another program needs it.
    services.dbus.packages = [ desktopPackage ];

    networking.firewall = lib.mkIf cfg.openFirewall {
      allowedUDPPorts = [ 5353 ];
      allowedTCPPorts = lib.optional (cfg.port != null) cfg.port;
    };
  };
}
