{
  description = "anysteno — cross-platform stenography typing app (any keyboard, any language)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system: {
      # Defined in shell.nix, so that plain `nix-shell` gives the same shell.
      devShells.default = import ./shell.nix {
        pkgs = import nixpkgs { inherit system; };
      };
    });
}
