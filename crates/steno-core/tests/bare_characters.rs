//! What a translation of one bare character means: spelling in a pack written
//! before translations were Plover-formatted, a word in a Plover dictionary.

use steno_core::{Formatter, Output, Pack};

const LAYOUT: &str = "key = [{ id = \"S-\", letter = \"S\", bank = \"left\" }]\n[map]\n";

/// Bare letters, as anysteno's first dictionaries spelled.
const OLD: &str = r#"{"THE": "the", "KAT": "cat", "KR": "c", "A": "a", "T": "t", "-P": "."}"#;

/// Plover's own entries for these strokes, one-character words included.
const PLOVER: &str = r##"{
    "TH": "this", "S": "is", "AEU": "a", "KAT": "cat", "1-R": "I", "HA*ERB": "#",
    "TP-PL": "{.}", "-G": "{^ing}", "KPA": "{}{-|}",
    "KR*": "{&c}", "A*": "{&a}", "T*": "{&t}", "S*": "{&s}"
}"##;

fn pack(dict: &str, user: Option<&str>) -> Pack {
    let meta = "code = \"t\"\nname = \"T\"\nlang = \"en\"\n";
    Pack::from_strs(meta, LAYOUT, dict, user).unwrap()
}

/// Write the strokes, then take them back one by one, checking every page.
#[track_caller]
fn writes(pack: &Pack, strokes: &[&str], expected: &str) {
    let mut f = Formatter::with_spaces(pack.spaces);
    let mut pages = Vec::new();
    for stroke in strokes {
        pages.push(f.text().to_string());
        f.apply(pack.dict.lookup(stroke).expect(stroke));
    }
    assert_eq!(f.text(), expected);
    while let Some(page) = pages.pop() {
        f.undo();
        assert_eq!(f.text(), page, "undoing {strokes:?}");
    }
}

#[test]
fn a_plover_dictionary_keeps_its_one_character_words() {
    let p = pack(PLOVER, None);
    writes(&p, &["TH", "S", "AEU", "KAT"], "this is a cat");
    writes(&p, &["S", "1-R", "KAT"], "is I cat");
    writes(&p, &["S", "HA*ERB", "TP-PL", "AEU", "KAT"], "is #. A cat");
    writes(&p, &["AEU", "KR*", "A*", "T*", "S"], "a cat is");
}

#[test]
fn an_old_dictionary_keeps_spelling_with_them() {
    let p = pack(OLD, None);
    writes(&p, &["KR", "A", "T", "THE"], "cat the");
    writes(&p, &["THE", "KR", "A", "T"], "thecat");
    writes(&p, &["KAT", "-P", "THE"], "cat. the");
}

#[test]
fn a_few_operators_do_not_change_what_an_old_file_meant() {
    let user = r#"{"-G": "{^ing}", "TP-PL": "{.}", "KPA": "{-|}", "*E": "{&é}",
                   "KR": "c", "A": "a", "T": "t"}"#;
    let plover_words = r#"{"THE": "the", "S": "{&s}"}"#;
    for p in [pack(user, None), pack(plover_words, Some(user))] {
        writes(&p, &["KR", "A", "T", "-G"], "cating");
        writes(&p, &["KR", "*E", "T"], "cét");
        writes(&p, &["KPA", "KR", "A", "T"], "Cat");
    }
}

#[test]
fn each_file_is_judged_on_its_own() {
    // A plain user.json over a Plover dictionary, and the reverse.
    let p = pack(PLOVER, Some(r#"{"-P": ".", "KR": "c"}"#));
    writes(&p, &["S", "AEU", "KAT", "-P", "S"], "is a cat. is");
    writes(&p, &["KR", "A*", "T*"], "cat");
    writes(&p, &["A*", "KR", "T*"], "act");

    let p = pack(OLD, Some(PLOVER));
    writes(&p, &["S", "AEU", "KR", "A", "T"], "is acat");
    writes(&p, &["TH", "S", "AEU", "KAT", "-P"], "this is a cat.");
}

#[test]
fn a_one_letter_word_can_be_written_for_either_kind_of_file() {
    let word = r#"{"AEU": "a{}", "TP-PL": "{.}"}"#;
    for dict in [OLD, PLOVER] {
        let p = pack(dict, Some(word));
        writes(&p, &["KAT", "AEU", "KAT"], "cat a cat");
        writes(&p, &["KAT", "TP-PL", "AEU", "KAT"], "cat. A cat");
    }
}

#[test]
fn any_character_joins_even_one_that_formatting_gives_a_meaning() {
    for c in (' '..='~').chain(['é', 'か']) {
        let entry = serde_json::to_string(&c).unwrap();
        let p = pack(&format!(r#"{{"KAT": "cat", "S": {entry}}}"#), None);
        writes(&p, &["KAT", "S", "S", "KAT"], &format!("cat{c}{c} cat"));
    }
}

#[test]
fn an_old_character_continues_text_written_elsewhere() {
    let p = pack(OLD, None);
    let mut f = Formatter::new().continuing();
    let typed = |text: &str| Output {
        backspaces: 0,
        text: text.to_string(),
    };
    assert_eq!(f.apply(p.dict.lookup("-P").unwrap()), typed("."));
    assert_eq!(f.apply(p.dict.lookup("KAT").unwrap()), typed(" cat"));
}
