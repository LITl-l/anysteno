//! What bare single characters write on the Practice page. Packs from before
//! translations were Plover-formatted must keep writing what they always wrote,
//! from files that are never rewritten; Plover dictionaries follow Plover.

use std::path::{Path, PathBuf};

use steno_core::defaults::{embedded, SUPERSEDED};

use super::{chord, profile};
use crate::app::{boot, Model};
use crate::state::Paths;

/// One-character entries people add themselves: a letter, punctuation, digits,
/// a space.
const CHARACTERS: &str =
    r#""KR": "c", "TP-PL": ".", "TP-L": "'", "S-P": "4", "SP": "7", "S-PS": " ""#;

/// What those entries write, next to words and to each other.
const WRITTEN: &[(&[&str], &str)] = &[
    (&["KR", "KR", "THE"], "cc the"),
    (&["KAT", "TP-PL", "THE"], "cat. the"),
    (&["KAT", "TP-L", "KR"], "cat'c"),
    (&["KAT", "S-P", "SP", "THE"], "cat47 the"),
    (&["KAT", "S-PS", "KR"], "cat c"),
];

fn superseded(code: &str, file: &str) -> Vec<&'static str> {
    let old: Vec<_> = SUPERSEDED
        .iter()
        .filter(|&&(c, f, _)| c == code && f == file)
        .map(|&(_, _, text)| text)
        .collect();
    assert!(!old.is_empty(), "{code}/{file} was never replaced");
    old
}

/// A profile whose packs folder holds the pack `code`, made of `files`.
/// Returns the profile and the pack's folder.
fn with_pack(name: &str, code: &str, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
    let dir = profile(name, None);
    let pack = dir.join("packs").join(code);
    std::fs::create_dir_all(&pack).unwrap();
    for (file, text) in files {
        std::fs::write(pack.join(file), text).unwrap();
    }
    (dir, pack)
}

/// Start the app on that profile as a returning user.
fn practice(dir: &Path, code: &str) -> Model {
    let settings = format!(
        r#"{{"pack_code":"{code}","mode":"InApp","enabled":true,"onboarded":true,"screen":"Practice"}}"#
    );
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    let m = Model::new(boot(Paths::at(dir.to_path_buf())));
    assert_eq!(m.pack().code, code);
    m
}

/// Play the strokes, check the page, then take them back one by one.
#[track_caller]
fn writes(m: &mut Model, strokes: &[&str], expected: &str) {
    m.clear_output();
    let mut pages = Vec::new();
    for stroke in strokes {
        pages.push(m.output());
        chord(m, stroke);
    }
    assert_eq!(m.output(), expected, "{strokes:?}");
    while let Some(page) = pages.pop() {
        m.undo();
        assert_eq!(m.output(), page, "undoing {strokes:?}");
    }
}

#[test]
fn an_edited_copy_of_any_earlier_english_dictionary_fingerspells() {
    let en = embedded("en-beginner").unwrap();
    for (n, old) in superseded("en-beginner", "dict.json").iter().enumerate() {
        let edited = old.replacen('{', "{\n  \"KAPT\": \"capt\",", 1);
        let (dir, pack) = with_pack(
            &format!("compat-en-{n}"),
            "en-beginner",
            &[
                ("pack.toml", en.pack_toml),
                ("layout.toml", en.layout_toml),
                ("dict.json", &edited),
            ],
        );
        let mut m = practice(&dir, "en-beginner");
        writes(&mut m, &["S", "A", "T", "THE"], "sat the");
        writes(&mut m, &["KAPT", "THE"], "capt the");
        let on_disk = std::fs::read_to_string(pack.join("dict.json")).unwrap();
        assert_eq!(on_disk, edited, "the user's file is theirs");
    }
}

#[test]
fn one_character_entries_in_user_json_join() {
    let en = embedded("en-beginner").unwrap();
    let (dir, _) = with_pack(
        "compat-user",
        "en-beginner",
        &[
            ("pack.toml", en.pack_toml),
            ("layout.toml", en.layout_toml),
            ("dict.json", en.dict_json),
            ("user.json", &format!("{{{CHARACTERS}}}")),
        ],
    );
    let mut m = practice(&dir, "en-beginner");
    for (strokes, expected) in WRITTEN {
        writes(&mut m, strokes, expected);
    }
    // The user's plain letter and the shipped ones spell one word together.
    writes(&mut m, &["KR", "A", "T"], "cat");
    writes(&mut m, &["T", "A", "KR", "T"], "tact");
}

#[test]
fn one_character_entries_in_user_json_join_the_built_in_copy_too() {
    let en = embedded("en-beginner").unwrap();
    let (dir, _) = with_pack(
        "compat-stand-in",
        "en-beginner",
        &[
            ("pack.toml", en.pack_toml),
            ("layout.toml", en.layout_toml),
            ("dict.json", "{ my edit"),
            ("user.json", &format!("{{{CHARACTERS}}}")),
        ],
    );
    let mut m = practice(&dir, "en-beginner");
    assert!(m.problems()[0].contains("dict.json"), "{:?}", m.problems());
    for (strokes, expected) in WRITTEN {
        writes(&mut m, strokes, expected);
    }
    writes(&mut m, &["KR", "A", "T"], "cat");
}

#[test]
fn one_character_entries_in_a_third_party_pack_join() {
    let en = embedded("en-beginner").unwrap();
    let (dir, _) = with_pack(
        "compat-third-party",
        "theirs",
        &[
            (
                "pack.toml",
                "code = \"theirs\"\nname = \"T\"\nlang = \"en\"\n",
            ),
            ("layout.toml", en.layout_toml),
            (
                "dict.json",
                &format!(r#"{{"KAT": "cat", "THE": "the", {CHARACTERS}}}"#),
            ),
        ],
    );
    let mut m = practice(&dir, "theirs");
    for (strokes, expected) in WRITTEN {
        writes(&mut m, strokes, expected);
    }
}

#[test]
fn a_kana_pack_that_never_heard_of_spaces_joins_its_kana() {
    let ja = embedded("ja-beginner").unwrap();
    for (n, old) in superseded("ja-beginner", "pack.toml").iter().enumerate() {
        let meta = old.replacen("\"ja-beginner\"", "\"my-kana\"", 1);
        let (dir, _) = with_pack(
            &format!("compat-kana-{n}"),
            "my-kana",
            &[
                ("pack.toml", &meta),
                ("layout.toml", ja.layout_toml),
                ("dict.json", ja.dict_json),
                ("user.json", r#"{"TKE": "です"}"#),
            ],
        );
        let mut m = practice(&dir, "my-kana");
        writes(&mut m, &["KA", "TPHA", "-B"], "かなん");
        writes(&mut m, &["KA", "TPHA", "TKE", "KA"], "かな ですか");
    }
}

#[test]
fn a_plover_dictionary_writes_its_one_letter_words_as_words() {
    let en = embedded("en-beginner").unwrap();
    let (dir, _) = with_pack(
        "compat-plover",
        "plover",
        &[
            (
                "pack.toml",
                "code = \"plover\"\nname = \"P\"\nlang = \"en\"\n",
            ),
            ("layout.toml", en.layout_toml),
            (
                "dict.json",
                r#"{"TH": "this", "S": "is", "AEU": "a", "EU": "I", "KAT": "cat",
                    "K": "{&c}", "A": "{&a}", "T": "{&t}"}"#,
            ),
        ],
    );
    let mut m = practice(&dir, "plover");
    writes(&mut m, &["TH", "S", "AEU", "KAT"], "this is a cat");
    writes(&mut m, &["S", "EU", "K", "A", "T"], "is I cat");
}
