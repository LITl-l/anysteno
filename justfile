# Recipes call the tools directly and never enter Nix themselves, so they also
# work with a plain Rust toolchain on macOS and Windows. With Nix, run them inside
# `nix develop` or as `nix develop -c just <recipe>`.

set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

# Any warning fails `lint`, except these two lints: main still has two cases of
# each, so they are only shown. Remove a flag once its cases are fixed.
clippy_flags := "-D warnings --force-warn clippy::redundant_closure --force-warn clippy::ptr_arg"

adapter := justfile_directory() / "target/debug/examples/trs_adapter"

# List the recipes
default:
    @just --list --unsorted

# Build the release binary, target/release/anysteno
build:
    cargo build --workspace --release

# Build without the `suppress` feature (debug; needs no libevdev)
build-no-suppress:
    cargo build --workspace --no-default-features

# Build and start the app (release)
run:
    cargo run -p steno-app --release

# Run all tests
test:
    cargo test --workspace

# Run clippy on all targets, with and without the `suppress` feature
lint:
    cargo clippy --workspace --all-targets -- {{ clippy_flags }}
    cargo clippy -p steno-app --no-default-features --all-targets -- {{ clippy_flags }}

# Lint and test in debug mode: run this before pushing
check: lint test

# Lint the CI workflow (needs actionlint, which the Nix shell has)
lint-ci:
    actionlint .github/workflows/ci.yml

# Check the chord spec and the code against it, about 10 minutes (needs trs, see specs/README.md)
[unix]
spec-chord: trs-adapter
    trs check specs/steno-core/ChordAccumulator.qnt
    trs conform specs/steno-core/ChordAccumulator.qnt --adapter "'{{ adapter }}' chord" --traces 200 --max-steps 20 --record .trs-out/chord

# Check the translator spec and the code against it, about 30 minutes (needs trs, see specs/README.md)
[unix]
spec-translator: trs-adapter
    trs check specs/steno-core/Translator.qnt
    trs conform specs/steno-core/Translator.qnt --adapter "'{{ adapter }}' translator" --traces 300 --max-steps 12 --record .trs-out/translator

[private]
trs-adapter:
    cargo build -p steno-core --example trs_adapter
