{
  description = "anysteno — cross-platform stenography typing app (any keyboard, any language)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };

        # System libraries needed at build & run time on Linux for:
        #   - nsh        (nsh-platform-linux: GTK >= 4.14, Pango, cairo)
        #   - rdev       (global key capture: X11 XInput/XTest; libevdev for the
        #                 key-suppressing grab backend)
        #   - enigo      (text injection: X11 XTest / libxdo)
        linuxLibs = with pkgs; [
          gtk4
          glib
          pango
          cairo
          gdk-pixbuf
          graphene
          harfbuzz
          libevdev
          xorg.libX11
          xorg.libXcursor
          xorg.libXrandr
          xorg.libXi
          xorg.libXtst
          xorg.libxcb
          libxkbcommon
          wayland
          libGL
          fontconfig
          freetype
          xdotool
        ];

        buildInputs = pkgs.lib.optionals pkgs.stdenv.isLinux linuxLibs;

        nativeBuildInputs = with pkgs; [
          rustc
          cargo
          rustfmt
          clippy
          pkg-config
          # nsh's QuickJS host is generated with bindgen (libclang).
          rustPlatform.bindgenHook
          # CI workflow linter (termination check: ci.yml must lint clean).
          actionlint
        ];

        libraryPath = pkgs.lib.makeLibraryPath buildInputs;
      in
      {
        devShells.default = pkgs.mkShell {
          inherit buildInputs nativeBuildInputs;
          # Window screenshots of the running app (X11 via XWayland).
          packages = pkgs.lib.optionals pkgs.stdenv.isLinux
            (with pkgs; [ imagemagick xorg.xwininfo ]);
          # rdev/enigo and GTK's GL renderer dlopen X11/GL libs at runtime.
          LD_LIBRARY_PATH = libraryPath;
          shellHook = ''
            echo "anysteno dev shell — rustc $(rustc --version)"
          '';
        };
      });
}
