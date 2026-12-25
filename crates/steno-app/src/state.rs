//! Persistent settings and on-disk pack discovery.
//!
//! Config lives in the platform config dir (`directories` crate):
//!   `<config>/anysteno/settings.json`
//!   `<config>/anysteno/packs/<code>/{pack.toml,layout.toml,dict.json,user.json}`
//!
//! On first run the embedded official packs are written into that folder so the
//! user can read and customise them; user edits are then loaded from disk.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use steno_core::defaults::{is_superseded, EmbeddedPack, EMBEDDED};
use steno_core::pack::Pack;

use crate::ui::theme::ThemeMode;

/// Where translated text goes while practising.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Show output only inside anysteno's own practice window.
    InApp,
    /// Inject output into whatever application is focused.
    SystemWide,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::InApp => "Type here",
            Mode::SystemWide => "Type into other apps",
        }
    }
}

/// Which screen the app is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Screen {
    #[default]
    Learn,
    Practice,
    Dictionary,
    Settings,
}

impl Screen {
    pub const ALL: [Screen; 4] = [
        Screen::Learn,
        Screen::Practice,
        Screen::Dictionary,
        Screen::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Screen::Learn => "Learn",
            Screen::Practice => "Practice",
            Screen::Dictionary => "Dictionary",
            Screen::Settings => "Settings",
        }
    }

    /// Screens where chording drives the engine rather than the UI. On the
    /// others the keyboard belongs to the widgets (searching, typing settings).
    pub fn captures_keys(self) -> bool {
        matches!(self, Screen::Learn | Screen::Practice)
    }
}

/// User-persisted settings.
///
/// A missing field takes its default, because an older `settings.json` lacks the
/// newer ones. An unknown one is refused, so that [`Paths::load_settings`] backs
/// the file up: a save would drop the field, and it may be a misspelt
/// `progress`. A field removed from here must therefore still be accepted.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub pack_code: String,
    pub mode: Mode,
    pub enabled: bool,
    pub theme: ThemeMode,
    pub screen: Screen,
    /// Whether the first-run walkthrough has been dismissed.
    pub onboarded: bool,
    /// Show the stroke hint before the first mistake, not just after one.
    pub show_hints: bool,
    /// Pack code → number of lessons finished.
    pub progress: BTreeMap<String, usize>,
    /// Last window size, so the app reopens the size the user left it.
    pub window: Option<[f32; 2]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            pack_code: "en-beginner".to_string(),
            mode: Mode::InApp,
            enabled: true,
            theme: ThemeMode::default(),
            screen: Screen::default(),
            onboarded: false,
            show_hints: true,
            progress: BTreeMap::new(),
            window: None,
        }
    }
}

impl Settings {
    /// Lessons finished in the given pack.
    pub fn lessons_done(&self, pack_code: &str) -> usize {
        self.progress.get(pack_code).copied().unwrap_or(0)
    }

    /// Record a finished lesson. Progress only moves forward, so replaying an
    /// earlier lesson can't take back what the user already unlocked.
    pub fn mark_lesson_done(&mut self, pack_code: &str, lesson_index: usize) {
        let done = self.progress.entry(pack_code.to_string()).or_insert(0);
        *done = (*done).max(lesson_index + 1);
    }
}

/// Resolved config-directory paths.
pub struct Paths {
    pub root: PathBuf,
    pub settings_file: PathBuf,
    pub packs_dir: PathBuf,
}

impl Paths {
    pub fn resolve() -> Self {
        let root = ProjectDirs::from("dev", "anysteno", "anysteno")
            .map(|d| d.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".anysteno"));
        Self::at(root)
    }

    /// Config rooted at `root` instead of the platform config dir.
    pub fn at(root: PathBuf) -> Self {
        Self {
            settings_file: root.join("settings.json"),
            packs_dir: root.join("packs"),
            root,
        }
    }

    pub fn load_settings(&self) -> LoadedSettings {
        let file = self.settings_file.display();
        let loaded = |problem, can_save| LoadedSettings {
            settings: Settings::default(),
            problem,
            can_save,
        };
        let bytes = match fs::read(&self.settings_file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let dangling = fs::symlink_metadata(&self.settings_file).is_ok();
                let problem = dangling.then(|| {
                    format!(
                        "{file} is a link to a file that does not exist, so settings and lesson \
                         progress start from scratch."
                    )
                });
                return loaded(problem, true);
            }
            Err(e) => {
                let problem = format!(
                    "{file} cannot be read ({e}). It was left as it is, and nothing you do now \
                     is saved. Make it readable, or move it away to start from scratch, then \
                     restart anysteno."
                );
                return loaded(Some(problem), false);
            }
        };
        if bytes.is_empty() {
            let problem =
                "settings.json was empty, so settings and lesson progress start from scratch.";
            return loaded(Some(problem.to_string()), true);
        }

        let (settings, damage) = parse_settings(&bytes);
        let Some(damage) = damage else {
            return LoadedSettings {
                settings,
                problem: None,
                can_save: true,
            };
        };
        let (outcome, can_save) = match self.back_up_settings(&bytes) {
            Ok(backup) => (
                format!(
                    "The damaged file is kept as {}. If you can repair it, close anysteno and \
                     put it back.",
                    backup.display()
                ),
                true,
            ),
            Err(e) => (
                format!(
                    "The damaged file could not be copied to a backup ({e}), so it was left as \
                     it is and nothing you do now is saved. Make {} writable, then restart \
                     anysteno.",
                    self.root.display()
                ),
                false,
            ),
        };
        LoadedSettings {
            settings,
            problem: Some(format!("settings.json is damaged: {damage} {outcome}")),
            can_save,
        }
    }

    /// Keep a copy of a damaged settings file, beside any earlier ones. The
    /// same damage seen again (nothing was saved in between) is one copy.
    fn back_up_settings(&self, bytes: &[u8]) -> io::Result<PathBuf> {
        let mut n = 1;
        loop {
            let path = self.root.join(match n {
                1 => "settings.damaged.json".to_string(),
                n => format!("settings.damaged-{n}.json"),
            });
            match File::options().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let written = file.write_all(bytes).and_then(|()| file.sync_all());
                    if written.is_err() {
                        let _ = fs::remove_file(&path);
                    }
                    return written.map(|()| path);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    if fs::read(&path).is_ok_and(|kept| kept == bytes) {
                        return Ok(path);
                    }
                    n += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let json = serde_json::to_string_pretty(settings)?;
        write_atomic(&self.settings_file, json.as_bytes())
    }

    /// Write the embedded official packs to disk on first run, and later bring
    /// their files up to date, never touching one the user may have edited.
    /// Returns what could not be written.
    pub fn seed_default_packs(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let _ = fs::create_dir_all(&self.packs_dir);
        if fs::read_dir(&self.packs_dir).is_err() {
            // `load_packs` reports this once, rather than here once per pack.
            return problems;
        }
        for embedded in EMBEDDED {
            let dir = self.packs_dir.join(embedded.code);
            if let Err(e) = fs::create_dir_all(&dir) {
                problems.push(format!("{}: could not be created: {e}", dir.display()));
                continue;
            }
            for (name, current) in embedded.files() {
                let path = dir.join(name);
                if !is_ours_to_write(&path, embedded, name) {
                    continue;
                }
                if let Err(e) = write_atomic(&path, current.as_bytes()) {
                    problems.push(format!("{}: could not be written: {e}", path.display()));
                }
            }
        }
        problems
    }
}

/// What start-up made of `settings.json`.
pub struct LoadedSettings {
    pub settings: Settings,
    /// What was wrong with the file and what became of it, for the user.
    pub problem: Option<String>,
    /// False while the file on disk holds something kept nowhere else, which
    /// a save would destroy.
    pub can_save: bool,
}

/// Read as much of a settings file as possible, and describe what is wrong
/// with it, if anything.
fn parse_settings(bytes: &[u8]) -> (Settings, Option<String>) {
    let text = match bytes {
        // What PowerShell's `>` writes, and Notepad as "Unicode".
        [0xFF, 0xFE, rest @ ..] => {
            let units = rest.as_chunks().0.iter().map(|u| u16::from_le_bytes(*u));
            String::from_utf16_lossy(&units.collect::<Vec<_>>())
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    // Windows editors add a byte order mark, which serde_json refuses.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let reason = match serde_json::from_str(text) {
        Ok(settings) if std::str::from_utf8(bytes).is_ok() => return (settings, None),
        Ok(_) => "it is not UTF-8 text".to_string(),
        Err(e) => e.to_string(),
    };
    let Ok(Value::Object(mut fields)) = serde_json::from_str(text) else {
        let damage =
            format!("{reason}. Settings and lesson progress therefore start from scratch.");
        return (Settings::default(), Some(damage));
    };

    // Take over one field at a time, so that a bad one costs only itself.
    let mut lost = Vec::new();
    if let Some(Value::Object(progress)) = fields.get_mut("progress") {
        progress.retain(|code, done| {
            let good = done.is_u64();
            if !good {
                lost.push(format!("progress in {code}"));
            }
            good
        });
    }
    let mut settings = Settings::default();
    let mut good = serde_json::Map::new();
    for (name, value) in fields {
        let mut with_field = good.clone();
        with_field.insert(name.clone(), value);
        match serde_json::from_value(Value::Object(with_field.clone())) {
            Ok(parsed) => (settings, good) = (parsed, with_field),
            Err(_) => lost.push(name),
        }
    }
    let damage = if lost.is_empty() {
        format!("{reason}. Its settings and lesson progress could still be read.")
    } else {
        format!(
            "{reason}. Not usable: {}. Everything else was kept.",
            lost.join(", ")
        )
    };
    (settings, Some(damage))
}

/// Replace `path` in one step, so that a crash or a full disk leaves either
/// the old contents or the new, never a part.
fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let path = follow_links(path)?;
    let old = fs::metadata(&path).ok().map(|m| m.permissions());
    // Renaming over a read-only file works on Unix, but it is not ours to undo.
    if old.as_ref().is_some_and(|p| p.readonly()) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let prefix = format!(".{name}.");
    remove_leftovers(&path, &prefix);

    let temporary = path.with_file_name(format!("{prefix}{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = File::create(&temporary)?;
        file.write_all(contents)?;
        if let Some(old) = old {
            file.set_permissions(old)?;
        }
        // Without this a power cut can keep the rename and lose the contents.
        file.sync_all()?;
        fs::rename(&temporary, &path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// The file `path` stands for. Renaming onto a link would replace the link
/// itself; `fs::canonicalize` would refuse one whose target does not exist yet.
fn follow_links(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        let Ok(target) = fs::read_link(&path) else {
            return Ok(path);
        };
        path = path.with_file_name("").join(target);
    }
    Err(io::Error::new(
        ErrorKind::InvalidInput,
        "too many links lead to one another",
    ))
}

/// Remove the temporary files of processes that were killed while saving
/// `path`.
fn remove_leftovers(path: &Path, prefix: &str) {
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
    let Ok(entries) = fs::read_dir(folder.unwrap_or(Path::new("."))) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix(prefix)?.strip_suffix(".tmp"));
        if pid.is_some_and(|pid| pid.parse::<u32>().is_ok()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Whether an official pack's file may be written: it is missing, exactly what
/// an earlier release shipped, or what an interrupted write left. Anything else
/// may be the user's work.
fn is_ours_to_write(path: &Path, embedded: &EmbeddedPack, name: &str) -> bool {
    match fs::read(path) {
        Ok(on_disk) => {
            embedded.is_cut_short(name, &on_disk)
                || std::str::from_utf8(&on_disk)
                    .is_ok_and(|text| is_superseded(embedded.code, name, text))
        }
        // A link to nowhere is "not found" too, but someone put it there.
        Err(e) => e.kind() == ErrorKind::NotFound && fs::symlink_metadata(path).is_err(),
    }
}

/// What [`load_packs`] found.
pub struct LoadedPacks {
    /// Sorted by code, each code once.
    pub packs: Vec<Pack>,
    /// Everything that went wrong, for the user.
    pub warnings: Vec<String>,
    /// Codes of the packs that are the embedded copy because none on disk
    /// loaded.
    pub stand_ins: Vec<String>,
}

/// Load every available pack: those on disk (user-editable), falling back to the
/// embedded copies for official ones that fail to load.
pub fn load_packs(packs_dir: &Path) -> LoadedPacks {
    let mut warnings = Vec::new();
    let mut paths = Vec::new();
    let listing = fs::read_dir(packs_dir);
    let listed = listing.is_ok();
    match listing {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) => paths.push(entry.path()),
                    Err(e) => warnings.push(format!("{}: {e}", packs_dir.display())),
                }
            }
        }
        Err(e) => warnings.push(format!(
            "{}: the packs folder cannot be read, so only the built-in packs are available: {e}",
            packs_dir.display()
        )),
    }

    let mut found = Vec::new();
    for path in paths {
        match fs::metadata(&path) {
            Ok(meta) if !meta.is_dir() => continue,
            Ok(_) => {}
            Err(e) => {
                warnings.push(format!("{}: {e}", path.display()));
                continue;
            }
        }
        match Pack::load_dir(&path) {
            Ok(mut pack) => {
                add_user_words(&mut pack, &path, &mut warnings);
                found.push((path, pack));
            }
            Err(e) => warnings.push(format!("{}: {e}", path.display())),
        }
    }

    // Everything from the saved choice to lesson progress goes by code, so only
    // one pack per code can be used. Prefer the folder named like the code: the
    // other is most likely a copy of it.
    found
        .sort_by_key(|(path, pack)| (pack.code.clone(), !path.ends_with(&pack.code), path.clone()));
    let mut packs: Vec<Pack> = Vec::new();
    let mut used = PathBuf::new();
    for (path, pack) in found {
        if packs.last().is_some_and(|last| last.code == pack.code) {
            warnings.push(format!(
                "{} has the same code, “{}”, as {} and is not used. Change `code` in its \
                 pack.toml, then press Reload packs.",
                path.display(),
                pack.code,
                used.display()
            ));
        } else {
            packs.push(pack);
            used = path;
        }
    }

    // Ensure the official packs are always present even if disk load failed.
    let mut stand_ins = Vec::new();
    for embedded in EMBEDDED {
        if !packs.iter().any(|p| p.code == embedded.code) {
            match embedded.load() {
                Ok(mut pack) => {
                    if listed {
                        let dir = packs_dir.join(embedded.code);
                        add_user_words(&mut pack, &dir, &mut warnings);
                    }
                    stand_ins.push(pack.code.clone());
                    packs.push(pack);
                }
                Err(e) => warnings.push(format!("embedded {}: {e}", embedded.code)),
            }
        }
    }

    packs.sort_by(|a, b| a.code.cmp(&b.code));
    LoadedPacks {
        packs,
        warnings,
        stand_ins,
    }
}

fn add_user_words(pack: &mut Pack, dir: &Path, warnings: &mut Vec<String>) {
    if let Err(e) = pack.add_user_words(dir) {
        warnings.push(format!(
            "{}: {e}. The pack works without the words in it; fix it, then press Reload packs.",
            dir.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack folder written by an earlier release is updated where it is
    /// untouched and left alone where the user edited it.
    #[test]
    fn seeding_refreshes_only_untouched_superseded_files() {
        use steno_core::defaults::{embedded, SUPERSEDED};

        let root = std::env::temp_dir().join(format!(
            "anysteno-seed-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let paths = Paths::at(root.clone());
        let ja = embedded("ja-beginner").unwrap();
        let en = embedded("en-beginner").unwrap();
        let old = |code: &str, file: &str| {
            SUPERSEDED
                .iter()
                .rev()
                .find(|&&(c, f, _)| c == code && f == file)
                .map(|&(_, _, text)| text)
                .unwrap()
        };

        // ja: the old pack.toml, untouched.
        let ja_dir = paths.packs_dir.join("ja-beginner");
        fs::create_dir_all(&ja_dir).unwrap();
        fs::write(ja_dir.join("pack.toml"), old("ja-beginner", "pack.toml")).unwrap();
        fs::write(ja_dir.join("layout.toml"), ja.layout_toml).unwrap();
        fs::write(ja_dir.join("dict.json"), ja.dict_json).unwrap();

        // en: the old dict.json with one word added by hand.
        let en_dir = paths.packs_dir.join("en-beginner");
        let edited = old("en-beginner", "dict.json").replacen('{', "{\n  \"KAPT\": \"capt\",", 1);
        fs::create_dir_all(&en_dir).unwrap();
        fs::write(en_dir.join("pack.toml"), en.pack_toml).unwrap();
        fs::write(en_dir.join("layout.toml"), en.layout_toml).unwrap();
        fs::write(en_dir.join("dict.json"), &edited).unwrap();

        paths.seed_default_packs();

        let read = |path: PathBuf| fs::read_to_string(path).unwrap();
        assert_eq!(read(ja_dir.join("pack.toml")), ja.pack_toml);
        assert_eq!(read(en_dir.join("dict.json")), edited);
        let _ = fs::remove_dir_all(&root);
    }

    /// A settings file written by the previous release must still load, keeping
    /// the user's pack choice rather than silently resetting to defaults.
    #[test]
    fn settings_from_an_older_version_still_parse() {
        let old = r#"{"pack_code":"ja-beginner","mode":"SystemWide","enabled":false}"#;
        let s: Settings = serde_json::from_str(old).expect("old settings parse");
        assert_eq!(s.pack_code, "ja-beginner");
        assert_eq!(s.mode, Mode::SystemWide);
        assert!(!s.enabled);
        // New fields fall back to their defaults.
        assert!(s.show_hints);
        assert_eq!(s.lessons_done("ja-beginner"), 0);
    }

    #[test]
    fn settings_round_trip() {
        let mut s = Settings::default();
        s.mark_lesson_done("en-beginner", 2);
        s.window = Some([800.0, 600.0]);
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.lessons_done("en-beginner"), 3);
        assert_eq!(back.window, Some([800.0, 600.0]));
    }

    #[test]
    fn progress_only_moves_forward() {
        let mut s = Settings::default();
        s.mark_lesson_done("en-beginner", 4);
        s.mark_lesson_done("en-beginner", 1); // replaying an earlier lesson
        assert_eq!(s.lessons_done("en-beginner"), 5);
    }

    #[test]
    fn progress_is_tracked_per_pack() {
        let mut s = Settings::default();
        s.mark_lesson_done("en-beginner", 0);
        assert_eq!(s.lessons_done("en-beginner"), 1);
        assert_eq!(s.lessons_done("ja-beginner"), 0);
    }
}
