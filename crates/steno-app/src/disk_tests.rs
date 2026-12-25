//! Damaged, missing and unwritable files, through the app's own start, save
//! and Reload: no progress, word or language choice may be lost, and every
//! problem must be told. One throwaway profile per test, under `target/`.

use std::fs;
use std::path::{Path, PathBuf};

use steno_core::defaults::{embedded, SUPERSEDED};

use crate::app::{boot, Model};
use crate::state::Paths;

const USER: &str = r#"{ "KAT": "kitty", "TPHU": "new word" }"#;
const SETTINGS: &str = r#"{
  "pack_code": "my-lang", "mode": "InApp", "enabled": true, "theme": "Light",
  "screen": "Settings", "onboarded": true, "show_hints": false,
  "progress": { "en-beginner": 5, "my-lang": 3 }, "window": [900.0, 700.0]
}"#;

/// A returning user with lessons done, whose own pack `my-lang` is active.
fn profile(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/disk-tests")
        .join(name);
    #[cfg(unix)]
    for locked in [root.clone(), root.join("packs")] {
        set_mode(&locked, 0o755);
    }
    let _ = fs::remove_dir_all(&root);
    let mine = root.join("packs/my-lang");
    fs::create_dir_all(&mine).unwrap();
    let en = embedded("en-beginner").unwrap();
    let meta = en
        .pack_toml
        .replace("en-beginner", "my-lang")
        .replace("English (Beginner)", "Mine");
    fs::write(mine.join("pack.toml"), meta).unwrap();
    fs::write(mine.join("layout.toml"), en.layout_toml).unwrap();
    fs::write(mine.join("dict.json"), en.dict_json).unwrap();
    fs::write(mine.join("user.json"), USER).unwrap();
    fs::write(root.join("settings.json"), SETTINGS).unwrap();
    root
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

fn model(root: &Path) -> Model {
    Model::new(boot(Paths::at(root.to_path_buf())))
}

/// Everything the user is told: the list in Settings and the status bar.
fn told(m: &Model) -> String {
    format!("{}\n{}", m.problems().join("\n"), m.status)
}

/// What the save timer does once the window has reported its size.
fn five_seconds(m: &mut Model) {
    m.set_window_size([1000.0, 800.0]);
    m.save_window_if_changed();
}

fn on_disk(root: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(root.join("settings.json")).unwrap()).unwrap()
}

/// Files in `root` apart from the ones a healthy profile has.
fn extra_files(root: &Path) -> Vec<PathBuf> {
    let mut extra: Vec<PathBuf> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| !p.ends_with("settings.json") && !p.ends_with("packs"))
        .collect();
    extra.sort();
    extra
}

fn utf16(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().flat_map(u16::to_le_bytes);
    [0xFF, 0xFE].into_iter().chain(units).collect()
}

/// `text` with the line ends of each system, LF first.
fn both_line_ends(text: &[u8]) -> [Vec<u8>; 2] {
    let lf: Vec<u8> = text.iter().copied().filter(|b| *b != b'\r').collect();
    let crlf = lf
        .split_inclusive(|b| *b == b'\n')
        .flat_map(|line| match line.strip_suffix(b"\n") {
            Some(line) => [line, b"\r\n"].concat(),
            None => line.to_vec(),
        })
        .collect();
    [lf, crlf]
}

// --- settings.json that is damaged ---------------------------------------------

#[test]
fn a_value_this_version_does_not_know_costs_only_that_value() {
    for (known, unknown) in [
        ("\"Light\"", "\"Solarized\""),
        ("\"Settings\"", "\"Stats\""),
        ("\"window\"", "\"from_the_future\""),
    ] {
        let root = profile("unknown-value");
        let damaged = SETTINGS.replace(known, unknown);
        fs::write(root.join("settings.json"), &damaged).unwrap();

        let mut m = model(&root);
        let message = told(&m);
        five_seconds(&mut m);

        assert_eq!(m.pack().code, "my-lang", "{unknown}");
        assert!(!m.onboarding(), "{unknown}");
        let saved = on_disk(&root);
        assert_eq!(saved["progress"]["my-lang"], 3, "{unknown}");
        assert_eq!(saved["progress"]["en-beginner"], 5, "{unknown}");
        let backup = extra_files(&root);
        assert_eq!(backup.len(), 1, "{unknown}: {backup:?}");
        assert_eq!(fs::read_to_string(&backup[0]).unwrap(), damaged);
        assert!(
            message.contains(&backup[0].display().to_string()),
            "{message}"
        );
    }
}

#[test]
fn one_bad_progress_entry_does_not_cost_the_others() {
    let root = profile("bad-progress");
    let damaged = SETTINGS.replace("\"my-lang\": 3", "\"my-lang\": -3");
    fs::write(root.join("settings.json"), damaged).unwrap();
    let mut m = model(&root);
    assert!(told(&m).contains("my-lang"), "{}", told(&m));
    five_seconds(&mut m);
    assert_eq!(on_disk(&root)["progress"]["en-beginner"], 5);
}

#[test]
fn settings_that_do_not_parse_are_backed_up_and_announced() {
    let bad_byte = SETTINGS.replace("InApp", "In\u{1}pp").into_bytes();
    let half = SETTINGS.as_bytes()[..SETTINGS.len() / 2].to_vec();
    for damaged in [half, b"[1, 2, 3]".to_vec(), bad_byte] {
        let root = profile("unparseable");
        fs::write(root.join("settings.json"), &damaged).unwrap();
        let mut m = model(&root);
        let message = told(&m);
        five_seconds(&mut m);
        on_disk(&root); // parses again

        let backup = extra_files(&root);
        assert_eq!(backup.len(), 1, "{backup:?}");
        assert_eq!(fs::read(&backup[0]).unwrap(), damaged);
        assert!(
            message.contains(&backup[0].display().to_string()),
            "{message}"
        );
    }
}

#[test]
fn the_wrong_text_encoding_does_not_cost_progress() {
    let mut latin1 = SETTINGS.as_bytes().to_vec();
    latin1[SETTINGS.find("Light").unwrap()] = 0xE9;
    for damaged in [latin1, utf16(SETTINGS)] {
        let root = profile("encoding");
        fs::write(root.join("settings.json"), &damaged).unwrap();
        let mut m = model(&root);
        assert!(told(&m).contains("settings.json"));
        five_seconds(&mut m);
        assert_eq!(on_disk(&root)["progress"]["my-lang"], 3);
        assert_eq!(fs::read(&extra_files(&root)[0]).unwrap(), damaged);
    }
}

#[test]
fn empty_settings_are_announced() {
    let root = profile("empty-settings");
    fs::write(root.join("settings.json"), "").unwrap();
    let mut m = model(&root);
    assert!(told(&m).contains("settings.json"));
    five_seconds(&mut m);
    assert_eq!(extra_files(&root), [] as [PathBuf; 0], "nothing to back up");
}

#[test]
fn a_second_damaged_start_keeps_the_first_backup() {
    let root = profile("second-damage");
    for damaged in ["{ first", "{ first", "{ second"] {
        fs::write(root.join("settings.json"), damaged).unwrap();
        five_seconds(&mut model(&root));
    }
    let mut kept: Vec<String> = extra_files(&root)
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, ["{ first", "{ second"], "each damage once");
}

#[test]
fn a_byte_order_mark_is_not_damage() {
    let root = profile("bom");
    fs::write(root.join("settings.json"), format!("\u{feff}{SETTINGS}")).unwrap();
    let words = root.join("packs/my-lang/user.json");
    fs::write(&words, format!("\u{feff}{USER}")).unwrap();
    let m = model(&root);
    assert_eq!(m.settings.lessons_done("my-lang"), 3);
    assert_eq!(m.pack().dict.lookup("TPHU"), Some("new word"));
    assert_eq!(told(&m).trim(), "");
}

/// Something is there but cannot be read, which is not a first run: whatever
/// it is, it must still be there afterwards.
#[test]
fn settings_that_cannot_be_read_are_left_alone_and_announced() {
    let root = profile("settings-directory");
    let file = root.join("settings.json");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let mut m = model(&root);
    assert!(told(&m).contains("settings.json"), "{}", told(&m));
    five_seconds(&mut m);
    assert!(file.is_dir());
    assert_eq!(extra_files(&root), [] as [PathBuf; 0]);
}

#[cfg(unix)]
#[test]
fn settings_without_read_permission_are_never_replaced() {
    let root = profile("settings-unreadable");
    let file = root.join("settings.json");
    set_mode(&file, 0o000);
    let mut m = model(&root);
    assert!(told(&m).contains("settings.json"), "{}", told(&m));
    five_seconds(&mut m);
    // Repaired while the app still runs with the defaults it started from.
    set_mode(&file, 0o644);
    m.set_enabled(false);
    m.persist_if_dirty();
    assert_eq!(fs::read_to_string(&file).unwrap(), SETTINGS);
}

#[cfg(unix)]
#[test]
fn damaged_settings_that_cannot_be_backed_up_are_not_overwritten() {
    let root = profile("no-backup");
    let elsewhere = root.join("packs/real.json");
    fs::write(&elsewhere, "{ damaged").unwrap();
    fs::remove_file(root.join("settings.json")).unwrap();
    std::os::unix::fs::symlink("packs/real.json", root.join("settings.json")).unwrap();
    set_mode(&root, 0o555);
    let mut m = model(&root);
    five_seconds(&mut m);
    let message = told(&m);
    set_mode(&root, 0o755);
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "{ damaged");
    assert!(message.contains("settings.json"), "{message}");
}

// --- saving ----------------------------------------------------------------------

#[test]
fn a_failed_save_is_told_once_and_retried() {
    let root = profile("read-only");
    let file = root.join("settings.json");
    let writable = fs::metadata(&file).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();

    let mut m = model(&root);
    m.settings.mark_lesson_done("my-lang", 6);
    five_seconds(&mut m);
    assert!(told(&m).contains("settings.json"), "{}", told(&m));
    assert_eq!(on_disk(&root)["progress"]["my-lang"], 3);

    // Something else is in the status bar now; the next failure leaves it be.
    m.status = "something newer".into();
    five_seconds(&mut m);
    m.set_window_size([1010.0, 800.0]);
    m.save_window_if_changed();
    assert_eq!(m.status, "something newer");

    fs::set_permissions(&file, writable).unwrap();
    five_seconds(&mut m);
    assert_eq!(on_disk(&root)["progress"]["my-lang"], 7);
    assert!(!told(&m).contains("settings.json"), "{}", told(&m));
}

/// Whoever reads settings.json during a save, or finds it after a crash, sees
/// a whole file: the old one or the new one.
#[cfg(unix)]
#[test]
fn a_save_replaces_the_file_in_one_step() {
    use std::io::Read;
    let root = profile("atomic");
    // Left by a process that was killed between writing and renaming.
    fs::write(root.join(".settings.json.1.tmp"), "{").unwrap();
    let mut m = model(&root);
    let mut before = fs::File::open(root.join("settings.json")).unwrap();
    five_seconds(&mut m);
    let mut seen = String::new();
    before.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, SETTINGS);
    assert_eq!(on_disk(&root)["window"][0], 1000.0);
    assert_eq!(extra_files(&root), [] as [PathBuf; 0], "no litter");
}

#[cfg(unix)]
#[test]
fn a_linked_settings_file_stays_a_link() {
    let root = profile("linked");
    let link = root.join("settings.json");
    let real = root.join("packs/real.json");
    fs::rename(&link, &real).unwrap();
    std::os::unix::fs::symlink("packs/real.json", &link).unwrap();
    five_seconds(&mut model(&root));
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(fs::read_to_string(&real).unwrap().contains("1000.0"));
    assert_eq!(extra_files(&root), [] as [PathBuf; 0]);
}

// --- packs -----------------------------------------------------------------------

#[test]
fn a_bad_user_json_is_named_and_the_pack_still_works() {
    let typo = br#"{ "KAT": "kitty", }"#.to_vec();
    for damaged in [Some(typo), Some(utf16(USER)), None] {
        let root = profile("bad-user");
        let words = root.join("packs/my-lang/user.json");
        fs::remove_file(&words).unwrap();
        match &damaged {
            Some(bytes) => fs::write(&words, bytes).unwrap(),
            None => fs::create_dir(&words).unwrap(),
        }
        let m = model(&root);
        assert_eq!(m.pack().code, "my-lang", "{damaged:?}");
        assert_eq!(m.pack().dict.lookup("KAT"), Some("cat"));
        assert!(told(&m).contains("user.json"), "{}", told(&m));
        assert!(!told(&m).contains("dict.json"), "{}", told(&m));
    }
}

#[test]
fn reload_keeps_the_working_pack_until_the_file_is_repaired() {
    // An official pack too: its embedded copy must not stand in for it.
    for code in ["my-lang", "en-beginner"] {
        let root = profile("reload");
        fs::write(
            root.join("settings.json"),
            SETTINGS.replacen("my-lang", code, 1),
        )
        .unwrap();
        model(&root); // writes the official packs
        let dict = root.join("packs").join(code).join("dict.json");
        let good = fs::read_to_string(&dict)
            .unwrap()
            .replacen('{', r#"{ "TPHA": "own word","#, 1);
        fs::write(&dict, &good).unwrap();

        let mut m = model(&root);
        fs::write(&dict, good.replacen(',', ",,", 1)).unwrap();
        m.reload_packs();
        m.persist_if_dirty();
        assert_eq!(m.pack().code, code);
        assert_eq!(m.pack().dict.lookup("TPHA"), Some("own word"));
        assert!(m.packs.iter().any(|p| p.code == code), "still in the menu");
        assert!(told(&m).contains("dict.json"), "{}", told(&m));
        assert_eq!(on_disk(&root)["pack_code"], code);

        fs::write(&dict, good.replace("own word", "repaired")).unwrap();
        m.reload_packs();
        assert_eq!(m.pack().dict.lookup("TPHA"), Some("repaired"));
        assert!(!told(&m).contains("dict.json"), "{}", told(&m));
    }
}

#[test]
fn starting_without_the_chosen_pack_says_so_and_keeps_the_choice() {
    let root = profile("start-broken");
    let meta = root.join("packs/my-lang/pack.toml");
    let good = fs::read_to_string(&meta).unwrap();
    fs::write(&meta, "code = ").unwrap();

    let mut m = model(&root);
    assert!(m.status.contains("my-lang"), "{}", told(&m));
    five_seconds(&mut m);
    m.reload_packs();
    m.persist_if_dirty();
    assert_eq!(on_disk(&root)["pack_code"], "my-lang");

    fs::write(&meta, good).unwrap();
    m.reload_packs();
    assert_eq!(m.pack().code, "my-lang");
}

#[test]
fn a_packs_folder_that_cannot_be_listed_is_reported() {
    let root = profile("packs-file");
    fs::remove_dir_all(root.join("packs")).unwrap();
    fs::write(root.join("packs"), "x").unwrap();
    let packs = root.join("packs").display().to_string();
    assert!(told(&model(&root)).contains(&packs));
}

#[cfg(unix)]
#[test]
fn pack_folders_that_cannot_be_reached_are_reported() {
    // No access at all, then names without access to what they name.
    for mode in [0o000, 0o444] {
        let root = profile("packs-locked");
        set_mode(&root.join("packs"), mode);
        let m = model(&root);
        set_mode(&root.join("packs"), 0o755);
        let problems = m.warnings.join("\n");
        assert!(problems.contains("denied"), "{mode:o}: {}", told(&m));
    }
    let root = profile("packs-dangling");
    std::os::unix::fs::symlink("nowhere", root.join("packs/gone")).unwrap();
    assert!(told(&model(&root)).contains("gone"));
}

#[test]
fn packs_that_share_a_code_are_named_and_the_choice_between_them_is_fixed() {
    let root = profile("same-code");
    // "Copy en-beginner as a starting point", and forget to change `code`.
    // Named to sort on either side of the official folder.
    let mine = fs::read_to_string(root.join("packs/my-lang/pack.toml")).unwrap();
    for folder in ["a-copy", "my-lang"] {
        let dir = root.join("packs").join(folder);
        fs::create_dir_all(&dir).unwrap();
        for file in ["layout.toml", "dict.json"] {
            let from = root.join("packs/my-lang").join(file);
            let text = fs::read_to_string(from).unwrap();
            fs::write(dir.join(file), text).unwrap();
        }
        fs::write(
            dir.join("pack.toml"),
            mine.replace("my-lang", "en-beginner"),
        )
        .unwrap();
    }
    let m = model(&root);
    let same: Vec<&str> = m
        .packs
        .iter()
        .filter(|p| p.code == "en-beginner")
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(
        same,
        ["English (Beginner)"],
        "the folder named like the code"
    );
    for folder in ["a-copy", "my-lang", "en-beginner"] {
        assert!(told(&m).contains(folder), "{folder}: {}", told(&m));
    }
}

// --- official packs ----------------------------------------------------------------

#[test]
fn official_files_cut_short_by_an_interrupted_write_are_repaired() {
    let en = embedded("en-beginner").unwrap();
    let ja = embedded("ja-beginner").unwrap();
    // Inside a kana, so that what is left is not even UTF-8.
    let kana = ja.dict_json.find('か').unwrap() + 1;
    let old = SUPERSEDED.iter().find(|s| s.0 == "en-beginner").unwrap().2;
    let cases: [(&str, &str, Option<&[u8]>); 7] = [
        ("en-beginner", "dict.json", Some(b"")),
        (
            "en-beginner",
            "dict.json",
            Some(&en.dict_json.as_bytes()[..300]),
        ),
        (
            "en-beginner",
            "dict.json",
            Some(&old.as_bytes()[..old.len() / 2]),
        ),
        ("en-beginner", "layout.toml", Some(b"")),
        ("en-beginner", "layout.toml", None),
        (
            "ja-beginner",
            "dict.json",
            Some(&ja.dict_json.as_bytes()[..kana]),
        ),
        (
            "ja-beginner",
            "pack.toml",
            Some(&ja.pack_toml.as_bytes()[..20]),
        ),
    ];
    let cases = cases.into_iter().flat_map(|(code, file, left)| {
        let left = match left {
            Some(bytes) => both_line_ends(bytes).map(Some),
            None => [None, None],
        };
        left.map(|left| (code, file, left))
    });
    for (code, file, left) in cases {
        let root = profile("cut-short");
        fs::write(
            root.join("settings.json"),
            SETTINGS.replacen("my-lang", code, 1),
        )
        .unwrap();
        model(&root); // writes the official packs
        let dir = root.join("packs").join(code);
        fs::write(dir.join("user.json"), USER).unwrap();
        match left {
            Some(bytes) => fs::write(dir.join(file), bytes).unwrap(),
            None => fs::remove_file(dir.join(file)).unwrap(),
        }

        let m = model(&root);
        let current = embedded(code).unwrap().files();
        let current = current.iter().find(|f| f.0 == file).unwrap().1;
        assert_eq!(fs::read_to_string(dir.join(file)).unwrap(), current);
        assert_eq!(m.pack().dict.lookup("TPHU"), Some("new word"));
        assert_eq!(told(&m).trim(), "");
    }
}

#[test]
fn official_files_the_user_edited_are_never_repaired() {
    let en = embedded("en-beginner").unwrap();
    let ja = embedded("ja-beginner").unwrap();
    let typo = en.dict_json.replacen(',', ",,", 1);
    let own = r#"{ "KAT": "kitty" }"#;
    // The last keys deleted: also what a cut leaves, but it still loads.
    let fewer_keys: Vec<&str> = en.layout_toml.lines().collect();
    let fewer_keys = fewer_keys[..fewer_keys.len() - 1].join("\n");
    let spaced = ja.pack_toml.split("spaces = false").next().unwrap();
    for (code, file, edited) in [
        ("en-beginner", "dict.json", typo.as_str()),
        ("en-beginner", "dict.json", own),
        ("en-beginner", "layout.toml", fewer_keys.as_str()),
        ("ja-beginner", "pack.toml", spaced),
    ] {
        for edited in both_line_ends(edited.as_bytes()) {
            let root = profile("edited");
            model(&root); // writes the official packs
            let path = root.join("packs").join(code).join(file);
            fs::write(&path, &edited).unwrap();
            model(&root);
            let kept = fs::read(&path).unwrap();
            assert!(kept == edited, "{}", String::from_utf8_lossy(&kept));
        }
    }
}

/// Windows builds used to write the official packs with CRLF.
#[test]
fn official_files_from_an_earlier_windows_build_are_brought_up_to_date() {
    for &(code, file, old) in SUPERSEDED {
        let root = profile("windows-build");
        let path = root.join("packs").join(code).join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let [_, old] = both_line_ends(old.as_bytes());
        let edited = [old.as_slice(), b"\r\n"].concat();
        fs::write(&path, &edited).unwrap();
        assert_eq!(told(&model(&root)).trim(), "");
        assert!(fs::read(&path).unwrap() == edited, "{code}/{file}: edited");

        fs::write(&path, &old).unwrap();
        assert_eq!(told(&model(&root)).trim(), "");
        let current = embedded(code).unwrap().files();
        let current = current.iter().find(|f| f.0 == file).unwrap().1;
        assert_eq!(fs::read_to_string(&path).unwrap(), current);
    }
}

/// An official pack whose own file is broken falls back to the built-in copy,
/// and the user's words are still theirs.
#[test]
fn the_built_in_copy_of_a_broken_pack_keeps_the_users_words() {
    let root = profile("stand-in");
    model(&root); // writes the official packs
    let dir = root.join("packs/en-beginner");
    fs::write(dir.join("dict.json"), "{ my edit").unwrap();
    fs::write(dir.join("user.json"), USER).unwrap();
    let m = model(&root);
    let en = m.packs.iter().find(|p| p.code == "en-beginner").unwrap();
    assert_eq!(en.dict.lookup("TPHU"), Some("new word"));
    assert!(told(&m).contains("dict.json"));
}
