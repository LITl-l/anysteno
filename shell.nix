# The dev shell, for both `nix develop` (flake.nix imports this file) and
# `nix-shell`.
#
# The default `pkgs` is the nixpkgs pinned in flake.lock, not <nixpkgs>: a
# channel can be old enough that its rustc cannot build our dependencies.
# `config` and `overlays` are empty so that the user's own do not apply either.
{ pkgs ?
    let
      locked = (builtins.fromJSON (builtins.readFile ./flake.lock)).nodes.nixpkgs.locked;
    in
    import
      (fetchTarball {
        url = "https://github.com/${locked.owner}/${locked.repo}/archive/${locked.rev}.tar.gz";
        sha256 = locked.narHash;
      })
      { config = { }; overlays = [ ]; }
}:

let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) isLinux;

  # System libraries needed at build & run time on Linux for:
  #   - nsh        (nsh-platform-linux: GTK >= 4.14, Pango, cairo)
  #   - rdev       (global key capture: X11 XInput/XTest; libevdev for the
  #                 key-suppressing grab backend)
  #   - enigo      (text injection: X11 XTest / libxdo)
  buildInputs = lib.optionals isLinux (with pkgs; [
    gtk4
    glib
    pango
    cairo
    gdk-pixbuf
    graphene
    harfbuzz
    libevdev
    libx11
    libxcursor
    libxrandr
    libxi
    libxtst
    libxcb
    libxkbcommon
    wayland
    libGL
    fontconfig
    freetype
    xdotool
  ]);
in
pkgs.mkShell {
  inherit buildInputs;

  nativeBuildInputs = with pkgs; [
    rustc
    cargo
    rustfmt
    clippy
    pkg-config
    # nsh's QuickJS host is generated with bindgen (libclang).
    rustPlatform.bindgenHook
    # Runs the recipes in ./justfile.
    just
    # CI workflow linter (termination check: ci.yml must lint clean).
    actionlint
  ];

  # Window screenshots of the running app (X11 via XWayland).
  packages = lib.optionals isLinux (with pkgs; [ imagemagick xwininfo ]);

  # rdev/enigo and GTK's GL renderer dlopen X11/GL libs at runtime.
  LD_LIBRARY_PATH = lib.makeLibraryPath buildInputs;

  shellHook = ''
    echo "anysteno dev shell — $(rustc --version)"
  '';
}
