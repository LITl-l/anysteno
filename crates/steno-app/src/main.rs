//! anysteno — cross-platform stenography for any keyboard, any language.

mod app;
#[cfg(test)]
mod disk_tests;
mod fonts;
mod platform;
mod state;
mod ui;

fn main() {
    // An explicit config dir runs the app against a throwaway profile (demos,
    // screenshots) without touching the user's settings and packs.
    let root = match std::env::var_os("ANYSTENO_CONFIG_DIR") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => state::Paths::resolve().root,
    };
    ui::run(root.to_string_lossy().into_owned());
}
