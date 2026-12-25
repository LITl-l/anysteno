//! Each screen, driven headlessly through nsh's test driver: the real root
//! component on a real engine, with presses, typing and key events, but no
//! window. One throwaway config profile per test, under `target/`.
//!
//! The driver's simulated keyboard presses and releases each key in one step
//! and reports no physical `code`, so a test can play single-key strokes only
//! (the app then reads the printed key). Multi-key chords and held-key
//! highlighting are covered against the model below.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crossbeam_channel::{unbounded, Receiver};
use nsh_core::element::Root;
use nsh_core::platform::{Idiom, Os};
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::Headless;
use rdev::{EventType, Key};
use steno_core::{Curriculum, Pack};

mod compat;

use super::keyboard::{Board, KeyState};
use crate::app::{boot, Model};
use crate::platform::capture::{Capture, Status, Tap};
use crate::platform::inject::{Injector, Press};
use crate::state::{Mode, Paths, Screen, Settings};
use crate::ui::theme::ThemeMode;

// --- harness -------------------------------------------------------------------

const SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// A fresh profile directory, optionally seeded with `settings.json`.
fn profile(name: &str, settings: Option<&str>) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/headless")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("profile dir");
    if let Some(json) = settings {
        std::fs::write(dir.join("settings.json"), json).expect("seed settings");
    }
    dir
}

/// Settings for a returning user on `screen` with the English pack.
fn returning(screen: &str) -> String {
    format!(
        r#"{{"pack_code":"en-beginner","mode":"InApp","enabled":true,"onboarded":true,"screen":"{screen}"}}"#
    )
}

fn start(dir: &Path) -> Headless {
    start_at(dir, 980.0, 760.0)
}

fn start_at(dir: &Path, width: f32, height: f32) -> Headless {
    let root = super::root(dir.to_string_lossy().into_owned());
    start_root(root, width, height)
}

fn start_root(root: Root, width: f32, height: f32) -> Headless {
    let mut config = EngineConfig::new(root);
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
    config.viewport = size(px(width), px(height));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    app
}

fn saved(dir: &Path) -> Settings {
    Paths::at(dir.to_path_buf()).load_settings().settings
}

fn english() -> Pack {
    steno_core::defaults::EMBEDDED
        .iter()
        .find(|p| p.code == "en-beginner")
        .expect("shipped pack")
        .load()
        .expect("parses")
}

/// The key a test presses to play the single-key stroke `stroke`, if it is one
/// whose physical key prints a letter.
fn single_key(pack: &Pack, stroke: &str) -> Option<String> {
    let ids = steno_core::parse_stroke(pack.layout.order(), stroke)?;
    let [id] = ids.as_slice() else { return None };
    pack.layout
        .physical_keys_for(id)
        .into_iter()
        .filter_map(|p| p.strip_prefix("Key"))
        .map(|letter| letter.to_ascii_lowercase())
        .min()
}

/// The physical keys a stroke's first chord lights up.
fn chord_keys(pack: &Pack, stroke: &str) -> Vec<String> {
    let ids = steno_core::parse_stroke(pack.layout.order(), stroke).expect("stroke parses");
    let mut keys: Vec<String> = ids
        .iter()
        .flat_map(|id| pack.layout.physical_keys_for(id))
        .map(str::to_string)
        .collect();
    keys.sort();
    keys
}

fn count(app: &Headless, selector: &str) -> usize {
    app.screen().count(selector).expect("selector parses")
}

// --- one test per screen ---------------------------------------------------------

#[test]
fn onboarding_shows_a_live_chord_and_hands_over_to_learn() {
    let dir = profile("onboarding", None);
    let mut app = start(&dir);

    app.wait_for("Welcome to anysteno").unwrap();
    assert!(app.shows("Press keys together, not one at a time"));
    assert!(app.shows("Try it:"));
    // The demo chord is outlined on the keyboard.
    let hinted: usize = Board::new(&english().layout, &[], &[])
        .rows
        .iter()
        .flatten()
        .map(|cap| count(&app, &format!("id:key-{}-hint", cap.physical)))
        .sum();
    assert!(hinted >= 2, "a chord has at least two keys outlined, saw {hinted}");

    app.press("Start the first lesson").unwrap();
    app.wait_for("English (Beginner) — lessons").unwrap();
    let s = saved(&dir);
    assert!(s.onboarded, "dismissing the walkthrough is remembered");
}

#[test]
fn learn_drill_judges_a_stroke_and_escape_leaves_it() {
    let dir = profile("learn", Some(&returning("Learn")));
    let mut app = start(&dir);
    let pack = english();
    let lesson = Curriculum::derive(&pack).get(0).expect("a first lesson").clone();
    let first = lesson.items.first().expect("lesson has items").clone();

    app.wait_for("English (Beginner) — lessons").unwrap();
    assert!(app.shows("next up"));
    app.press("id:start-lesson-0").unwrap();
    app.wait_for(&format!("word 1 of {}", lesson.items.len())).unwrap();
    assert!(app.shows(&first.text), "the prompt shows the word to chord");
    assert!(app.shows("chord the word above"));

    match first.strokes.first().and_then(|s| single_key(&pack, s)) {
        Some(key) if first.strokes.len() == 1 => {
            app.press_key(&key).unwrap();
            app.wait_for("Correct").unwrap();
            app.wait_for(&format!("word 2 of {}", lesson.items.len())).unwrap();
        }
        _ => {
            // Not playable as one key: any other key is a miss, which reveals
            // the hint rather than advancing.
            app.press_key("z").unwrap();
            app.wait_for("1 try on this word").unwrap();
        }
    }

    app.press_key("escape").unwrap();
    app.wait_for("English (Beginner) — lessons").unwrap();
}

#[test]
fn practice_feeds_strokes_and_clears() {
    let dir = profile("practice", Some(&returning("Practice")));
    let mut app = start(&dir);
    let pack = english();

    app.wait_for("recent strokes").unwrap();
    assert!(app.shows("Type here"));
    assert!(app.shows("Chord something — what you write appears here."));

    // What the engine makes of the key the test plays.
    let mut engine = steno_core::Engine::new(pack.clone());
    engine.on_key(&steno_core::KeyEvent::down("KeyA"));
    let stroke = engine
        .on_key(&steno_core::KeyEvent::up("KeyA"))
        .stroke
        .expect("a released key completes a stroke");

    app.press_key("a").unwrap();
    app.wait_for(&stroke).unwrap();
    assert!(app.shows("1"), "the stroke counter moved");

    app.press("Clear").unwrap();
    app.wait_for("Chord something — what you write appears here.").unwrap();
    app.wait_for("—").unwrap();
}

#[test]
fn lookup_finds_a_word_and_paints_its_chord() {
    let dir = profile("lookup", Some(&returning("Dictionary")));
    let mut app = start(&dir);
    let pack = english();

    app.wait_for("Dictionary").unwrap();
    assert!(app.shows("87 entries in “English (Beginner)”. Search by word or by stroke."));

    app.type_text("id:search", "cat").unwrap();
    app.wait_for("KAT").unwrap();
    // Typing in the search box is text, not chords: nothing was translated.
    assert_eq!(saved(&dir).screen, crate::state::Screen::Dictionary);

    app.press("text:cat").unwrap();
    app.wait_for("id:chord").unwrap();
    for key in chord_keys(&pack, "KAT") {
        assert_eq!(count(&app, &format!("id:key-{key}-hint")), 1, "{key} is outlined");
    }

    app.press("Clear").unwrap();
    app.wait_for_gone("text:Clear", SETTLE)
        .unwrap();
}

#[test]
fn settings_changes_apply_and_reach_disk() {
    let dir = profile("settings", Some(&returning("Settings")));
    let mut app = start(&dir);

    app.wait_for("Language").unwrap();
    assert!(app.shows("Packs on disk"));
    assert!(app.shows("all loaded"));

    app.press("Light").unwrap();
    app.wait_until("theme saved", SETTLE, |_| saved(&dir).theme == ThemeMode::Light)
        .unwrap();

    app.press("Translate chords").unwrap();
    app.wait_for("translation off").unwrap();
    assert!(!saved(&dir).enabled);

    app.press("id:pack-menu").unwrap();
    app.wait_for("日本語 (Beginner)").unwrap();
    app.press("text:日本語 (Beginner)").unwrap();
    app.wait_until("pack saved", SETTLE, |_| saved(&dir).pack_code == "ja-beginner")
        .unwrap();
}

#[test]
fn keyboard_view_shows_resting_keys_and_navigation_switches_screens() {
    let dir = profile("keyboard", Some(&returning("Practice")));
    let mut app = start(&dir);
    let pack = english();

    app.wait_for("left hand").unwrap();
    assert!(app.shows("vowels") && app.shows("right hand"), "legend");
    let board = Board::new(&pack.layout, &[], &[]);
    for cap in board.rows.iter().flatten() {
        let state = if cap.steno.is_some() { "rest" } else { "inert" };
        assert_eq!(
            count(&app, &format!("id:key-{}-{state}", cap.physical)),
            1,
            "{} is drawn {state}",
            cap.physical
        );
    }
    // Steno letters are drawn on the keys that chord.
    for (letter, _) in board.rows.iter().flatten().filter_map(|c| c.steno.clone()) {
        assert!(app.shows(&letter), "{letter} is printed on its key");
    }

    app.press("Dictionary").unwrap();
    app.wait_for("id:search").unwrap();
    assert_eq!(count(&app, "id:keyboard"), 0, "no keyboard until a word is chosen");
}

#[test]
fn file_problems_are_shown_on_screen_with_where_the_backup_is() {
    let dir = profile("damaged-settings", Some("{ damaged"));
    let backup = dir.join("settings.damaged.json").display().to_string();
    let mut app = start(&dir);
    // In the status bar at once, whatever the screen, and kept in Settings.
    app.wait_for("Welcome to anysteno").unwrap();
    let problems = Model::new(boot(Paths::at(dir.clone()))).problems();
    assert!(problems[0].contains(&backup), "{problems:?}");
    assert!(app.shows(&problems[0]));
    app.press("Start the first lesson").unwrap();
    app.press("Settings").unwrap();
    app.wait_for("1 problem(s)").unwrap();

    let dir = profile("unsaved-settings", Some(&returning("Settings")));
    let file = dir.join("settings.json");
    let mut app = start(&dir);
    app.wait_for("all loaded").unwrap();
    // A folder in its place: a save fails on every system.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    app.press("Light").unwrap();
    app.wait_for("1 problem(s)").unwrap();
}

/// A returning user of a pack of their own: English with this dictionary, and
/// `edit` applied to its layout.
fn own_pack(name: &str, screen: &str, dict: &str, edit: impl Fn(&str) -> String) -> PathBuf {
    let dir = profile(name, Some(&returning(screen).replace("en-beginner", "own")));
    let en = steno_core::defaults::embedded("en-beginner").expect("shipped pack");
    let pack = dir.join("packs/own");
    std::fs::create_dir_all(&pack).expect("pack dir");
    std::fs::write(pack.join("pack.toml"), en.pack_toml.replace("en-beginner", "own")).unwrap();
    std::fs::write(pack.join("layout.toml"), edit(en.layout_toml)).unwrap();
    std::fs::write(pack.join("dict.json"), dict).unwrap();
    dir
}

/// `a` also starts the entry `A/K`, which is what answering `a` and then `k`
/// amounts to for the engine.
#[test]
fn learn_accepts_a_word_that_starts_a_longer_entry() {
    let dict = r#"{"A": "a", "K": "k", "A/K": "joined"}"#;
    let mut app = start(&own_pack("learn-prefix", "Learn", dict, str::to_string));
    app.press("id:start-lesson-0").unwrap();

    app.wait_for("word 1 of 3").unwrap();
    app.press_key("c").unwrap(); // A
    app.wait_for("word 2 of 3").unwrap();
    app.press_key("s").unwrap(); // K
    app.wait_for("word 3 of 3").unwrap();

    // "joined" takes both strokes: after one, the screen says it is waiting
    // and lights up the next chord.
    assert_eq!(count(&app, "id:key-KeyC-hint"), 1);
    app.press_key("c").unwrap();
    app.wait_for("A so far — the word takes another stroke").unwrap();
    assert_eq!(count(&app, "id:key-KeyC-hint"), 0);
    assert_eq!(count(&app, "id:key-KeyS-hint"), 1);
    app.press_key("s").unwrap();
    app.wait_for("Lesson complete").unwrap();
    assert!(app.shows("100%"), "no right answer was judged wrong");
}

#[test]
fn learn_judges_a_wrong_stroke_at_once_even_if_it_starts_a_longer_entry() {
    let dict = r#"{"A": "a", "K": "k", "O": "o", "O/K": "ok"}"#;
    let mut app = start(&own_pack("learn-wrong", "Learn", dict, str::to_string));
    app.press("id:start-lesson-0").unwrap();
    app.wait_for("word 1 of 4").unwrap();
    app.press_key("v").unwrap(); // O
    app.wait_for("Not quite — that gave “o”").unwrap();
    app.press_key("c").unwrap(); // A
    app.wait_for("word 2 of 4").unwrap();
}

#[test]
fn space_gives_up_on_a_half_written_word() {
    let dict = r#"{"A": "a", "K": "k", "A/K": "joined"}"#;
    let mut app = start(&own_pack("learn-space", "Learn", dict, str::to_string));
    app.press("id:start-lesson-0").unwrap();
    app.press_key("c").unwrap();
    app.press_key("s").unwrap();
    app.wait_for("word 3 of 3").unwrap();
    app.press_key("c").unwrap();
    app.press_key("space").unwrap();
    app.wait_for("Not quite — that gave “a”").unwrap();
    assert!(!app.shows("A so far — the word takes another stroke"));
}

/// With hints off, a chord the dictionary cannot name is a miss like any other.
#[test]
fn an_unmatched_chord_reveals_the_hint() {
    let dir = own_pack("learn-no-match", "Learn", r#"{"A": "a"}"#, str::to_string);
    let settings = returning("Learn").replace("en-beginner", "own");
    let settings = settings.replacen('{', r#"{"show_hints":false,"#, 1);
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    let mut app = start(&dir);
    app.press("id:start-lesson-0").unwrap();
    app.wait_for("chord it — a hint appears if you miss").unwrap();
    app.press_key("s").unwrap(); // K
    app.wait_for("Not quite — that gave “K (no match)”").unwrap();
    app.wait_for("1 try on this word").unwrap();
    assert!(!app.shows("chord it — a hint appears if you miss"));
}

/// English with the number bar a Plover layout has, on the digit 1.
fn number_bar(layout: &str) -> String {
    layout
        .replace("key = [", "key = [\n  { id = \"#\", letter = \"#\", bank = \"left\" },")
        .replace("[map]", "[map]\nNum1 = \"#\"")
}

#[test]
fn a_steno_key_on_the_number_row_is_taught_and_plays() {
    let dict = r##"{"A": "a", "K": "k", "#": "number"}"##;
    let mut app = start(&own_pack("learn-digit", "Learn", dict, number_bar));
    app.press("id:start-lesson-0").unwrap();
    for (word, key) in ["c", "s", "1"].into_iter().enumerate() {
        app.wait_for(&format!("word {} of 3", word + 1)).unwrap();
        app.press_key(key).unwrap();
    }
    app.wait_for("Lesson complete").unwrap();

    app.press("Dictionary").unwrap();
    app.wait_for("number").unwrap();
    assert!(!app.shows("cannot be chorded"));
}

#[test]
fn digits_are_text_in_a_field_even_when_they_chord() {
    let dict = r##"{"#": "bar", "KAT": "route 11"}"##;
    let dir = own_pack("lookup-digit", "Dictionary", dict, number_bar);
    let mut app = start(&dir);
    app.wait_for("bar").unwrap();
    app.type_text("id:search", "11").unwrap();
    app.wait_for_gone("text:bar", SETTLE).unwrap();
    assert!(app.shows("route 11"));

    let mut m = Model::new(boot(Paths::at(dir)));
    m.navigate(crate::state::Screen::Practice);
    m.typing = true;
    assert!(!m.key("Digit1", "1", true, false));
    assert!(m.held().is_empty());
}

#[test]
fn a_digit_does_nothing_in_a_pack_that_does_not_map_it() {
    let mut m = model("model-digit", "Practice");
    m.key("KeyA", "a", true, false);
    let held = m.held();
    m.key("Digit1", "1", true, false);
    m.key("Digit1", "1", false, false);
    assert_eq!(m.held(), held, "the chord in progress is untouched");
    m.key("KeyA", "a", false, false);
    assert_eq!(m.practice.feed.len(), 1);
}

#[test]
fn a_lesson_of_one_word_says_so() {
    let dir = own_pack("learn-one", "Learn", r#"{"A": "a"}"#, str::to_string);
    let mut app = start(&dir);
    app.wait_for("id:start-lesson-0").unwrap();
    assert!(app.screen().texts().iter().any(|t| t.ends_with("· 1 word")));
}

#[test]
fn the_lesson_summary_counts_the_pack_in_use() {
    // The chosen pack is gone, so another one is open.
    let settings = returning("Learn").replace("en-beginner", "gone");
    let mut app = start(&profile("learn-pack-gone", Some(&settings)));
    app.press("id:start-lesson-0").unwrap();
    answer_the_first_word(&mut app);
    skip_the_rest(&mut app);
    let total = Curriculum::derive(&english()).len();
    app.wait_for(&format!("1 of {total} lessons finished")).unwrap();
}

/// Answer word 1 of the first English lesson.
fn answer_the_first_word(app: &mut Headless) {
    let pack = english();
    let curriculum = Curriculum::derive(&pack);
    let items = &curriculum.get(0).expect("a first lesson").items;
    let key = single_key(&pack, &items[0].strokes[0]).expect("the first word is one key");
    app.wait_for(&format!("word 1 of {}", items.len())).unwrap();
    app.press_key(&key).unwrap();
    app.wait_for("Correct").unwrap();
}

fn skip_the_rest(app: &mut Headless) {
    while count(app, "text:Skip word") > 0 {
        app.press("Skip word").unwrap();
    }
}

#[test]
fn a_lesson_counts_from_the_first_right_answer() {
    let dir = profile("learn-skipped", Some(&returning("Learn")));
    let mut app = start(&dir);
    let total = Curriculum::derive(&english()).len();
    app.press("id:start-lesson-0").unwrap();
    app.press_key("d").unwrap(); // R, not the first word
    app.wait_for("1 try on this word").unwrap();
    skip_the_rest(&mut app);

    app.wait_for("No word answered correctly").unwrap();
    assert!(app.shows("This lesson does not count as finished yet. One right answer is enough."));
    assert!(app.shows(&format!("0 of {total} lessons finished")));
    assert!(!app.shows("Lesson complete"));
    // Finishing the next lesson would mark this one as finished too.
    assert_eq!(count(&app, "text:Next lesson"), 0);
    assert_eq!(saved(&dir).lessons_done("en-beginner"), 0);

    app.press("Repeat").unwrap();
    answer_the_first_word(&mut app);
    skip_the_rest(&mut app);
    app.wait_for("Lesson complete").unwrap();
    assert!(app.shows(&format!("1 of {total} lessons finished")));
    assert_eq!(count(&app, "text:Next lesson"), 1);
    app.wait_until("progress saved", SETTLE, |_| saved(&dir).lessons_done("en-beginner") == 1)
        .unwrap();
}

#[test]
fn skipping_through_a_finished_lesson_takes_nothing_back() {
    let settings = returning("Learn").replacen('{', r#"{"progress":{"en-beginner":2},"#, 1);
    let dir = profile("learn-skipped-again", Some(&settings));
    let mut app = start(&dir);
    let total = Curriculum::derive(&english()).len();
    app.press("id:start-lesson-0").unwrap();
    skip_the_rest(&mut app);

    app.wait_for("No word answered correctly").unwrap();
    assert!(app.shows("This lesson still counts as finished from before."));
    assert!(app.shows(&format!("2 of {total} lessons finished")));
    assert_eq!(count(&app, "text:Next lesson"), 1);
    assert_eq!(saved(&dir).lessons_done("en-beginner"), 2);
}

#[test]
fn lookup_does_not_show_a_chord_that_cannot_be_played() {
    // Holding K and T gives K-T, which this dictionary lacks.
    let mut app = start(&own_pack("lookup-dead", "Dictionary", r#"{"KT": "kit"}"#, str::to_string));
    app.wait_for("KT").unwrap();
    app.press("text:kit").unwrap();
    app.wait_for("id:chord").unwrap();
    for key in ["KeyS", "KeyP"] {
        assert_eq!(count(&app, &format!("id:key-{key}-hint")), 0, "{key} is outlined");
    }
    assert!(app.shows("cannot be chorded"));
}

#[test]
fn settings_count_one_lesson_in_the_singular() {
    for (done, text) in [(1, "1 lesson finished in this pack."), (2, "2 lessons finished in this pack.")] {
        let progress = format!(r#"{{"progress":{{"en-beginner":{done}}},"#);
        let settings = returning("Settings").replacen('{', &progress, 1);
        let mut app = start(&profile("settings-count", Some(&settings)));
        app.wait_for(text).unwrap();
    }
}

#[test]
fn settings_name_the_steno_keys_that_nothing_plays() {
    // -F bound to a misspelt steno key, -Z to a key that does not exist, and
    // -D to one that chords but is not drawn.
    let dir = own_pack("settings-unbound", "Settings", "{}", |layout| {
        layout
            .replace(r#"KeyU = "-F""#, r#"KeyU = "F-""#)
            .replace(r#"Quote = "-Z""#, r#"Qoute = "-Z""#)
            .replace(r#"LeftBracket = "-D""#, r#"BackSlash = "-D""#)
    });
    let mut app = start(&dir);
    app.wait_for("Not shown on the keyboard diagram: -D. They still chord — the diagram only draws the main letter block.")
        .unwrap();
    app.wait_for("No key plays: -F, -Z. Lessons leave out the words that need them; check [map] in the pack's layout.toml.")
        .unwrap();
}

// --- the model, for what the driver's keyboard cannot play ----------------------

fn model(name: &str, screen: &str) -> Model {
    let dir = profile(name, Some(&returning(screen)));
    Model::new(boot(Paths::at(dir)))
}

#[test]
fn held_keys_light_up_until_the_chord_is_released() {
    let mut m = model("model-held", "Practice");
    assert!(m.key("KeyA", "a", true, false));
    assert!(m.key("KeyK", "k", true, false));
    let board = Board::new(&m.pack().layout, &m.held(), &[]);
    assert_eq!(board.state_of("KeyA"), Some(KeyState::Held));
    assert_eq!(board.state_of("KeyK"), Some(KeyState::Held));

    m.key("KeyA", "a", false, false);
    m.key("KeyK", "k", false, false);
    let board = Board::new(&m.pack().layout, &m.held(), &[]);
    assert_eq!(board.state_of("KeyA"), Some(KeyState::Resting));
    assert_eq!(m.practice.feed.len(), 1, "one chord, one stroke");
}

#[test]
fn every_one_stroke_word_chord_writes_its_word() {
    let mut m = model("model-chord", "Practice");
    let pack = m.pack().clone();
    let chords: Vec<(String, String)> = pack
        .dict
        .entries()
        .map(|(s, w)| (s, steno_core::display(w)))
        .filter(|(s, w)| {
            !s.contains('/') && w.chars().count() > 1 && chord_keys(&pack, s).len() >= 2
        })
        .map(|(s, w)| (s.to_string(), w))
        .collect();
    assert!(!chords.is_empty(), "the shipped pack has word chords");

    for (stroke, word) in chords {
        m.clear_output();
        // Hold the chord's keys (one physical key per steno key) as the
        // window reports them, then release, then settle with Space.
        let ids = steno_core::parse_stroke(pack.layout.order(), &stroke).unwrap();
        let codes: Vec<&str> = ids
            .iter()
            .map(|id| dom_code(pack.layout.physical_keys_for(id)[0]))
            .collect();
        for code in &codes {
            m.key(code, "", true, false);
        }
        for code in &codes {
            m.key(code, "", false, false);
        }
        m.key("Space", " ", true, false);
        assert_eq!(m.output(), word, "{stroke} via {codes:?}");
    }
}

/// Play one stroke of the active pack as the window reports it.
fn chord(m: &mut Model, stroke: &str) {
    let pack = m.pack().clone();
    let ids = steno_core::parse_stroke(pack.layout.order(), stroke).expect("stroke parses");
    let codes: Vec<&str> = ids
        .iter()
        .map(|id| dom_code(pack.layout.physical_keys_for(id)[0]))
        .collect();
    for code in &codes {
        m.key(code, "", true, false);
    }
    for code in &codes {
        m.key(code, "", false, false);
    }
}

#[test]
fn fingerspelled_letters_join_and_words_stay_spaced() {
    let mut m = model("model-format", "Practice");
    for stroke in ["KR", "A", "T", "THE"] {
        chord(&mut m, stroke);
    }
    assert_eq!(m.output(), "cat the");
    chord(&mut m, "*");
    assert_eq!(m.output(), "cat");
    m.undo();
    assert_eq!(m.output(), "ca");
}

#[test]
fn japanese_is_written_without_spaces() {
    let mut m = model("model-format-ja", "Practice");
    let ja = m
        .packs
        .iter()
        .position(|p| p.code == "ja-beginner")
        .expect("shipped pack");
    m.set_pack(ja);
    for stroke in ["KA", "TPHA", "-B"] {
        chord(&mut m, stroke);
    }
    assert_eq!(m.output(), "かなん");
}

/// The DOM `KeyboardEvent.code` a backend reports for a layout key name.
fn dom_code(layout_name: &str) -> &str {
    match layout_name {
        "SemiColon" => "Semicolon",
        "LeftBracket" => "BracketLeft",
        "RightBracket" => "BracketRight",
        "BackSlash" => "Backslash",
        "Dot" => "Period",
        other => other,
    }
}

#[test]
fn typing_in_a_field_never_chords() {
    let mut m = model("model-typing", "Practice");
    m.typing = true;
    assert!(!m.key("KeyA", "a", true, false));
    assert!(m.held().is_empty());

    // Leaving the screen takes the field with it, focus report or not.
    m.navigate(crate::state::Screen::Learn);
    assert!(m.wants_keys());
}

// --- a global capture that fails ------------------------------------------------
//
// Always on a fake capture: a real one would take the keyboard of whoever runs
// the tests.

fn refused_observer(_: Tap) -> Receiver<String> {
    let (report, failure) = unbounded();
    report.send("no display".to_string()).unwrap();
    failure
}

/// Settings for a returning user who types into other applications.
fn system_wide() -> String {
    returning("Practice").replace("InApp", "SystemWide")
}

/// Hands the fake captures to the component, whose props must be comparable, by
/// profile directory.
static CAPTURES: std::sync::Mutex<Vec<(String, Capture)>> = std::sync::Mutex::new(Vec::new());

#[component]
fn AppOnFakeCapture(props: super::AppProps) -> impl IntoElement {
    let dir = props.config_dir.get();
    let mut captures = CAPTURES.lock().unwrap();
    let mine = captures.iter().position(|(d, _)| *d == dir);
    let (_, capture) = captures.swap_remove(mine.expect("the test left a capture"));
    super::window(Model::new(boot(Paths::at(dir.into()))).with_capture(capture))
}

/// The app in system-wide mode on a fake capture.
fn start_on(capture: Capture, name: &str) -> Headless {
    start_with(capture, name, &system_wide())
}

fn start_with(capture: Capture, name: &str, settings: &str) -> Headless {
    let dir = profile(name, Some(settings));
    let config_dir = dir.to_string_lossy().into_owned();
    CAPTURES.lock().unwrap().push((config_dir.clone(), capture));
    let root = crate::fonts::register(Root::new::<AppOnFakeCapture>(move || super::AppProps {
        config_dir: Prop::new(config_dir.clone()),
    }));
    start_root(root, 980.0, 760.0)
}

#[test]
fn a_capture_that_dies_while_in_use_is_reported_on_screen() {
    let (capture, grab) = Capture::fake(refused_observer);
    let mut app = start_on(capture, "capture-dies");
    app.wait_for("Raw keys are held back — the other app sees only the translation.")
        .unwrap();

    grab.send("device lost".to_string()).unwrap();
    let reason = "device lost — and watching keys failed too: no display";
    app.wait_for(&format!("The keys you press are not being captured: {reason}."))
        .unwrap();
    app.wait_for(&format!("global capture is not running: {reason}")).unwrap();
}

#[test]
fn a_capture_that_dies_on_another_screen_is_reported_on_return() {
    let dir = profile("model-capture-away", Some(&system_wide()));
    let (capture, grab) = Capture::fake(refused_observer);
    let mut m = Model::new(boot(Paths::at(dir))).with_capture(capture);
    m.tick();
    assert_eq!(m.suppression_status(), Status::Suppressing);

    m.navigate(Screen::Learn);
    drop(grab);
    m.tick();
    m.navigate(Screen::Practice);
    assert!(m.tick(), "the screen is told to redraw");
    assert!(m.tick(), "and again once the fallback has failed");
    assert!(matches!(m.suppression_status(), Status::Unavailable(_)));
}

// --- moving between screens, and what must stay on them ---------------------------

/// Add `entries` to the English pack of the profile at `dir`, as a user would.
fn user_dictionary(dir: &std::path::Path, entries: &str) {
    let paths = Paths::at(dir.to_path_buf());
    paths.seed_default_packs();
    std::fs::write(paths.packs_dir.join("en-beginner/user.json"), entries).expect("user.json");
}

#[test]
fn a_key_let_go_on_another_screen_leaves_the_chord() {
    for away in [Screen::Learn, Screen::Dictionary, Screen::Settings] {
        let mut m = model("model-left-key", "Practice");
        m.key("KeyC", "c", true, false);
        m.navigate(away);
        assert!(m.held().is_empty(), "left for {away:?} with a key in the chord");
        m.key("KeyC", "c", false, false);
        m.navigate(Screen::Practice);
        chord(&mut m, "THE");
        assert_eq!(m.output(), "the", "after {away:?}");
    }
}

#[test]
fn a_key_still_down_on_return_writes_nothing() {
    let mut m = model("model-held-return", "Practice");
    m.key("KeyC", "c", true, false);
    m.navigate(Screen::Dictionary);
    m.navigate(Screen::Practice);
    m.key("KeyC", "c", true, true);
    assert!(m.held().is_empty());
    m.key("KeyC", "c", false, false);
    assert_eq!((m.output().as_str(), m.practice.feed.len()), ("", 0));
    chord(&mut m, "THE");
    assert_eq!(m.output(), "the");
}

/// The global capture does not mark auto-repeat, so a key held all along looks
/// pressed anew each time it repeats.
#[test]
fn a_captured_key_still_down_on_return_writes_nothing() {
    let mut desk = Desk::new("model-captured-return", "", &system_wide());
    desk.play(&[('+', Key::KeyC)]);
    assert_eq!(desk.model.held(), ["A"]);
    for screen in [Screen::Settings, Screen::Practice] {
        desk.model.navigate(screen);
        desk.play(&[('+', Key::KeyC)]);
        desk.play(&[('+', Key::KeyC)]);
        assert!(desk.model.held().is_empty(), "on {screen:?}");
    }
    desk.play(&[('-', Key::KeyC)]);
    assert_eq!((desk.document.text().as_str(), desk.model.practice.feed.len()), ("", 0));

    // Let go, it chords again.
    desk.chord(&[Key::KeyC]);
    assert_eq!(desk.model.practice.feed.len(), 1);
}

/// The other way round: a key that went down on another screen belongs to the
/// application until it comes up.
#[test]
fn a_captured_key_that_went_down_elsewhere_is_no_part_of_a_chord() {
    let mut desk = Desk::new("model-captured-before", "", &system_wide());
    desk.model.navigate(Screen::Settings);
    desk.play(&[]);
    desk.play(&[('+', Key::KeyC)]);
    desk.model.navigate(Screen::Practice);
    desk.play(&[]);
    desk.play(&[('+', Key::KeyC)]);
    assert!(desk.model.held().is_empty());
    desk.play(&[('-', Key::KeyC)]);
    assert!(desk.model.practice.feed.is_empty());
}

#[test]
fn a_captured_key_let_go_on_another_screen_chords_again() {
    let mut desk = Desk::new("model-captured-left", "", &system_wide());
    desk.play(&[('+', Key::KeyC)]);
    desk.model.navigate(Screen::Dictionary);
    assert!(desk.model.held().is_empty());
    desk.play(&[('-', Key::KeyC)]);
    desk.model.navigate(Screen::Practice);
    desk.play(&[]);
    desk.chord(&[Key::KeyC]);
    assert_eq!(desk.model.practice.feed.len(), 1);
}

#[test]
fn switching_translation_off_and_on_drops_the_key_that_was_down() {
    let mut desk = Desk::new("model-toggle", "", &system_wide());
    desk.play(&[('+', Key::KeyC)]);
    for on in [false, true] {
        desk.model.set_enabled(on);
        desk.play(&[]);
        desk.play(&[('+', Key::KeyC)]);
        assert!(desk.model.held().is_empty(), "with translation {on}");
    }
    desk.play(&[('-', Key::KeyC)]);
    assert_eq!((desk.document.text().as_str(), desk.model.practice.feed.len()), ("", 0));
}

#[test]
fn a_key_down_when_the_walkthrough_ends_is_dropped() {
    let mut m = Model::new(boot(Paths::at(profile("model-walkthrough-key", None))));
    m.key("KeyC", "c", true, false);
    m.finish_onboarding();
    assert!(m.held().is_empty());
}

#[test]
fn a_key_down_when_a_lesson_starts_is_dropped() {
    let mut m = model("model-lesson-key", "Learn");
    m.key("KeyC", "c", true, false);
    m.start_lesson(0);
    assert!(m.held().is_empty());
}

/// A finished stroke that waits for a longer entry belongs to the page it was
/// chorded on: it is written there, and joins nothing on the next screen.
#[test]
fn a_stroke_still_waiting_is_settled_on_the_page_it_was_chorded_on() {
    let dir = profile("model-waiting", Some(&returning("Practice")));
    user_dictionary(&dir, r#"{"KAT/-S": "cats"}"#);
    let mut m = Model::new(boot(Paths::at(dir)));
    chord(&mut m, "KAT");
    assert_eq!(m.pending(), ["KAT"], "waits for KAT/-S");
    m.navigate(Screen::Learn);
    assert!(m.pending().is_empty());
    assert_eq!(m.output(), "cat");
}

/// The same goes for a word whose first stroke was played in a lesson, except
/// that nothing is written there: the lesson goes on where it was.
#[test]
fn a_half_written_word_does_not_wait_while_its_lesson_is_left() {
    let dict = r#"{"A": "a", "K": "k", "A/K": "joined"}"#;
    let mut app = start(&own_pack("learn-left", "Learn", dict, str::to_string));
    app.press("id:start-lesson-0").unwrap();
    app.press_key("c").unwrap(); // A
    app.press_key("s").unwrap(); // K
    app.wait_for("word 3 of 3").unwrap();
    app.press_key("c").unwrap();
    app.wait_for("A so far — the word takes another stroke").unwrap();

    app.press("text:Practice").unwrap();
    app.wait_for("recent strokes").unwrap();
    app.press("text:Learn").unwrap();
    app.wait_for("word 3 of 3").unwrap();
    assert!(!app.shows("A so far — the word takes another stroke"));
    assert!(!app.shows("1 try on this word"), "leaving is no answer");
    app.press_key("s").unwrap();
    app.wait_for("Not quite — that gave “k”").unwrap();
}

/// Undo removes one stroke at a time while strokes wait, and only then the word
/// before them. The button and the chord are the same thing.
#[test]
fn undo_takes_back_what_is_waiting_before_what_is_written() {
    for by in ["the chord", "the button"] {
        let undo = |m: &mut Model| match by {
            "the chord" => chord(m, "*"),
            _ => m.undo(),
        };
        let dir = profile("model-undo-waiting", Some(&returning("Practice")));
        user_dictionary(&dir, r#"{"KAT/-S": "cats", "KAT/-S/-D": "catsed"}"#);
        let mut m = Model::new(boot(Paths::at(dir)));
        for stroke in ["HAT", "KAT", "-S"] {
            chord(&mut m, stroke);
        }
        assert_eq!((m.output().as_str(), m.pending().len()), ("hat", 2));
        undo(&mut m);
        assert_eq!((m.output().as_str(), m.pending()), ("hat", vec!["KAT".into()]), "{by}");
        undo(&mut m);
        assert_eq!((m.output().as_str(), m.pending().len()), ("hat", 0), "{by}");
        undo(&mut m);
        assert_eq!(m.output(), "", "{by}: nothing waits, so the word goes");
    }
}

#[test]
fn undoing_a_waiting_stroke_takes_it_off_the_screen() {
    let dict = r#"{"A": "a", "K": "k", "A/K": "joined"}"#;
    let mut app = start(&own_pack("practice-undo-waiting", "Practice", dict, str::to_string));
    app.press_key("s").unwrap(); // K
    app.press_key("c").unwrap(); // A
    app.wait_for("waiting on: A (press space to settle)").unwrap();
    app.press("Undo").unwrap();
    app.wait_until("nothing waits", SETTLE, |app| {
        !app.shows("waiting on: A (press space to settle)")
    })
    .unwrap();
    assert_eq!(count(&app, "id:output"), 1, "the word before stays");
}

#[test]
fn undo_in_a_lesson_takes_back_one_stroke_of_a_half_written_word() {
    let dict = r#"{"A": "a", "K": "k", "A/K/A": "joined"}"#;
    let mut app = start(&own_pack("learn-undo", "Learn", dict, str::to_string));
    app.press("id:start-lesson-0").unwrap();
    for key in ["c", "s", "c", "s"] {
        app.press_key(key).unwrap();
    }
    app.wait_for("A/K so far — the word takes another stroke").unwrap();
    app.press_key("t").unwrap(); // the undo stroke
    app.wait_for("A so far — the word takes another stroke").unwrap();
    for key in ["s", "c"] {
        app.press_key(key).unwrap();
    }
    app.wait_for("Lesson complete").unwrap();
    assert!(app.shows("100%"), "undo is no answer");
}

#[test]
fn changing_language_drops_the_chord_on_show() {
    let dir = profile("lookup-language", Some(&returning("Dictionary")));
    let mut app = start(&dir);
    app.wait_for("id:search").unwrap();
    app.type_text("id:search", "world").unwrap();
    app.press("text:world").unwrap();
    app.wait_for("id:chord").unwrap();
    app.press("text:Settings").unwrap();
    app.wait_for("id:pack-menu").unwrap();
    app.press("id:pack-menu").unwrap();
    app.press("text:日本語 (Beginner)").unwrap();
    app.wait_until("pack saved", SETTLE, |_| saved(&dir).pack_code == "ja-beginner")
        .unwrap();
    app.press("text:Dictionary").unwrap();
    app.wait_for("id:search").unwrap();
    assert_eq!(count(&app, "id:chord"), 0);
}

#[test]
fn the_walkthrough_offers_no_other_screen_until_it_is_done() {
    let mut app = start(&profile("walkthrough-nav", None));
    app.wait_for("Welcome to anysteno").unwrap();
    for screen in Screen::ALL {
        assert_eq!(count(&app, &format!("text:{}", screen.label())), 0, "{screen:?}");
    }
    app.press("Start the first lesson").unwrap();
    app.wait_for("English (Beginner) — lessons").unwrap();
    app.press("text:Settings").unwrap();
    app.wait_for("Packs on disk").unwrap();
}

#[test]
fn the_walkthrough_shows_what_a_chord_wrote() {
    let dir = profile("walkthrough-answer", None);
    // `A` begins a longer entry, yet the walkthrough promises the word at once.
    user_dictionary(&dir, r#"{"A": "apple", "A/A": "apples"}"#);
    let mut app = start(&dir);
    app.wait_for("Welcome to anysteno").unwrap();
    app.press_key("c").unwrap();
    app.wait_for("text:apple").unwrap();
    // The undo chord it goes on to describe takes the word away again.
    app.press_key("t").unwrap();
    app.wait_for_gone("text:apple", SETTLE).unwrap();
}

/// "Hold the outlined keys", it says, so there must be one key per letter.
#[test]
fn the_walkthrough_outlines_exactly_the_keys_to_hold() {
    for pack in steno_core::defaults::EMBEDDED {
        let code = pack.code;
        let pack = pack.load().expect("parses");
        let settings = returning("Learn")
            .replace("en-beginner", code)
            .replace(r#""onboarded":true"#, r#""onboarded":false"#);
        let mut app = start(&profile(&format!("walkthrough-{code}"), Some(&settings)));
        app.wait_for("Welcome to anysteno").unwrap();
        let outlined: Vec<&str> = Board::new(&pack.layout, &[], &[])
            .rows
            .iter()
            .flatten()
            .map(|cap| cap.physical)
            .filter(|key| count(&app, &format!("id:key-{key}-hint")) == 1)
            .collect();
        let letters: std::collections::HashSet<_> =
            outlined.iter().map(|key| pack.layout.steno_for(key)).collect();
        assert!(outlined.len() >= 2, "{code}: a chord");
        assert_eq!(letters.len(), outlined.len(), "{code}: {outlined:?}");
    }
}

fn bounds(app: &Headless, selector: &str) -> Bounds<Points> {
    app.screen()
        .layout(selector)
        .expect("one view")
        .unwrap_or_else(|| panic!("{selector} is laid out"))
        .bounds
}

#[test]
fn the_drills_keyboard_is_centred_under_its_word() {
    let dir = profile("wide-drill", Some(&returning("Learn")));
    let mut app = start_at(&dir, 1270.0, 930.0);
    app.wait_for("id:start-lesson-0").unwrap();
    app.press("id:start-lesson-0").unwrap();
    app.wait_for("id:keyboard").unwrap();
    let centre = |b: Bounds<Points>| b.origin.x.0 + b.size.width.0 / 2.0;
    let (word, keys) = (centre(bounds(&app, "id:prompt")), centre(bounds(&app, "id:keyboard")));
    assert!((word - keys).abs() <= 1.0, "word at {word}, keyboard at {keys}");
}

/// However much has been written, the end of the text, the keyboard and the
/// strokes all stay in the window, and the start is a scroll away.
#[test]
fn practice_keeps_the_newest_text_and_the_keyboard_in_the_window() {
    for (width, height) in [(720.0, 560.0), (1270.0, 930.0)] {
        let dir = profile(&format!("long-{width}"), Some(&returning("Practice")));
        let line = "the quick brown fox jumps over the lazy dog ".repeat(20);
        user_dictionary(&dir, &format!(r#"{{"A": "{}"}}"#, line.trim_end()));
        let mut app = start_at(&dir, width, height);
        app.wait_for("recent strokes").unwrap();
        let bottom = |b: Bounds<Points>| b.origin.y.0 + b.size.height.0;
        let check = |app: &Headless, when: &str| {
            let (page, text) = (bounds(app, "id:page"), bounds(app, "id:output"));
            assert!(page.size.height.0 >= 20.0, "{when}: no room for a line: {page:?}");
            assert!(
                (bottom(text) - bottom(page)).abs() <= 1.0,
                "{when} at {width}x{height}: text ends at {}, page at {}",
                bottom(text),
                bottom(page)
            );
            let status_bar = bounds(app, "text:ready").origin.y.0;
            for part in ["id:page", "id:keyboard", "id:feed"] {
                let b = bounds(app, part);
                assert!(
                    b.origin.y.0 >= 0.0 && bottom(b) <= status_bar,
                    "{when} at {width}x{height}: {part} is at {b:?}"
                );
            }
        };
        for _ in 0..12 {
            app.press_key("c").unwrap();
        }
        check(&app, "after writing");

        app.wheel("id:page", point(px(0.0), px(-100_000.0))).unwrap();
        let (page, text) = (bounds(&app, "id:page"), bounds(&app, "id:output"));
        assert!((page.origin.y.0 - text.origin.y.0).abs() <= 1.0, "the start can be read again");

        app.press_key("c").unwrap();
        check(&app, "writing after scrolling back");

        app.set_viewport(size(px(width + 60.0), px(height + 40.0))).unwrap();
        app.set_viewport(size(px(width), px(height))).unwrap();
        check(&app, "after resizing");
    }
}

/// Any press takes the keyboard focus off the shell, whether or not the button
/// is still there afterwards; the next chord must reach the app all the same.
#[test]
fn chords_still_arrive_after_any_button() {
    let mut app = start(&profile("focus-drill", None));
    let judged = |app: &mut Headless, after: &str| {
        app.press_key("t").unwrap();
        app.press_key("d").unwrap();
        app.wait_for("1 try on this word")
            .unwrap_or_else(|e| panic!("after {after}: {e}"));
    };
    app.wait_for("Welcome to anysteno").unwrap();
    app.press("Start the first lesson").unwrap();
    app.wait_for("id:start-lesson-0").unwrap();
    app.press("id:start-lesson-0").unwrap();
    judged(&mut app, "Start");
    app.press("Skip word").unwrap();
    judged(&mut app, "Skip word");

    skip_the_rest(&mut app);
    app.press("Repeat").unwrap();
    judged(&mut app, "Repeat");
    answer_the_first_word(&mut app);
    skip_the_rest(&mut app);
    app.press("Next lesson").unwrap();
    judged(&mut app, "Next lesson");
    app.press("End lesson").unwrap();
    app.press("id:start-lesson-0").unwrap();
    judged(&mut app, "End lesson and Start");

    app.press("text:Practice").unwrap();
    for (button, strokes) in [("Clear", "1"), ("Undo", "2"), ("Type here", "3")] {
        app.press(button).unwrap();
        app.press_key("c").unwrap();
        app.wait_for(&format!("text:{strokes}"))
            .unwrap_or_else(|e| panic!("after {button}: {e}"));
    }
}

// --- typing into another application ----------------------------------------------

/// The other application, reduced to a document with the cursor at its end.
#[derive(Clone)]
struct Document {
    text: Rc<RefCell<String>>,
    /// How many more key presses get through before typing fails.
    presses_left: Rc<Cell<usize>>,
}

impl Document {
    fn text(&self) -> String {
        self.text.borrow().clone()
    }

    fn press(&self, press: Press) -> anyhow::Result<()> {
        let left = self.presses_left.get();
        anyhow::ensure!(left > 0, "injection failed");
        self.presses_left.set(left - 1);
        let mut text = self.text.borrow_mut();
        match press {
            Press::Char(c) => text.push(c),
            Press::Return => text.push('\n'),
            Press::Tab => text.push('\t'),
            Press::Backspace => {
                text.pop();
            }
        }
        Ok(())
    }
}

/// A model that types into a [`Document`], and the hands that chord it.
struct Desk {
    model: Model,
    document: Document,
    hands: Box<dyn FnMut(EventType) -> bool>,
}

impl Desk {
    fn new(name: &str, document: &str, settings: &str) -> Self {
        let dir = profile(name, Some(settings));
        let (capture, grab) = Capture::fake(refused_observer);
        // A dropped sender would say that the grab has ended.
        std::mem::forget(grab);
        let other = Document {
            text: Rc::new(RefCell::new(document.to_string())),
            presses_left: Rc::new(Cell::new(usize::MAX)),
        };
        let keys = {
            let other = other.clone();
            Box::new(move |press| other.press(press))
        };
        let injector = Injector::with_keys(keys, Arc::clone(&capture.gate));
        let hands = Box::new(capture.hands());
        let mut model = Model::new(boot(Paths::at(dir)))
            .with_capture(capture)
            .with_injector(injector);
        model.tick();
        Desk {
            model,
            document: other,
            hands,
        }
    }

    /// Play `+KeyS` / `-KeyS` events, and let the app act on them.
    fn play(&mut self, events: &[(char, Key)]) {
        for (way, key) in events {
            (self.hands)(match way {
                '+' => EventType::KeyPress(*key),
                _ => EventType::KeyRelease(*key),
            });
        }
        self.model.tick();
    }

    fn chord(&mut self, keys: &[Key]) {
        let down = keys.iter().map(|k| ('+', *k));
        let up = keys.iter().map(|k| ('-', *k));
        self.play(&down.chain(up).collect::<Vec<_>>());
    }
}

const HAT: [Key; 3] = [Key::KeyR, Key::KeyC, Key::KeyP];
const UNDO: [Key; 1] = [Key::KeyT];
const KAT: [Key; 3] = [Key::KeyS, Key::KeyC, Key::KeyP];

#[test]
fn a_shortcut_on_chord_keys_types_nothing_and_the_next_word_is_whole() {
    let mut desk = Desk::new("desk-shortcut", "one two three", &system_wide());
    desk.play(&[
        ('+', Key::ControlLeft),
        ('+', Key::KeyC),
        ('-', Key::KeyC),
        ('-', Key::ControlLeft),
    ]);
    assert_eq!(desk.document.text(), "one two three");
    assert!(desk.model.practice.feed.is_empty(), "no stroke");
    desk.chord(&KAT);
    assert_eq!(desk.document.text(), "one two three cat");
}

#[test]
fn a_modifier_in_the_middle_of_a_chord_leaves_no_key_held() {
    let mut desk = Desk::new("desk-mid-chord", "", &system_wide());
    desk.play(&[('+', Key::KeyS), ('+', Key::KeyC), ('+', Key::ShiftRight)]);
    assert!(desk.model.held().is_empty());
    desk.play(&[('-', Key::KeyS), ('-', Key::KeyC), ('-', Key::ShiftRight)]);
    assert_eq!(desk.document.text(), "");
    desk.chord(&KAT);
    assert_eq!(desk.document.text(), " cat");
}

#[test]
fn undo_after_switching_to_other_apps_leaves_their_text_alone() {
    let mut desk = Desk::new("desk-switch", "my own document", &returning("Practice"));
    chord(&mut desk.model, "KAT");
    chord(&mut desk.model, "HAT");
    assert_eq!(desk.model.output(), "cat hat");

    desk.model.set_mode(Mode::SystemWide);
    desk.model.tick();
    desk.chord(&UNDO);
    desk.chord(&UNDO);
    assert_eq!(desk.document.text(), "my own document");
    assert_eq!(desk.model.output(), "cat hat", "the page keeps what undo cannot reach");

    desk.chord(&KAT);
    assert_eq!(desk.document.text(), "my own document cat");
    desk.chord(&UNDO);
    desk.chord(&UNDO);
    assert_eq!(desk.document.text(), "my own document");
}

#[test]
fn the_first_letter_after_switching_to_other_apps_leads_with_a_space() {
    let mut desk = Desk::new("desk-switch-letter", "doc", &returning("Practice"));
    chord(&mut desk.model, "KR");
    desk.model.set_mode(Mode::SystemWide);
    desk.model.tick();
    desk.chord(&[Key::KeyW]); // T
    assert_eq!(desk.document.text(), "doc t");
}

#[test]
fn undo_back_on_the_page_does_not_take_back_words_typed_elsewhere() {
    let mut desk = Desk::new("desk-switch-back", "", &system_wide());
    desk.chord(&KAT);
    desk.model.set_mode(Mode::InApp);
    desk.model.undo();
    assert_eq!((desk.model.output().as_str(), desk.document.text().as_str()), (" cat", " cat"));
}

#[test]
fn undo_stops_at_anything_the_user_did_in_the_other_application() {
    let acts: [&[EventType]; 3] = [
        &[EventType::ButtonPress(rdev::Button::Left)],
        &[EventType::KeyPress(Key::Return), EventType::KeyRelease(Key::Return)],
        &[EventType::KeyPress(Key::ControlLeft), EventType::KeyRelease(Key::ControlLeft)],
    ];
    for act in acts {
        let mut desk = Desk::new("desk-act", "", &system_wide());
        desk.chord(&KAT);
        for event in act {
            assert!(!(desk.hands)(*event), "{event:?} reaches the application");
        }
        // Whatever it was, the cursor is now behind other text.
        *desk.document.text.borrow_mut() = "my own document".to_string();
        desk.chord(&UNDO);
        assert_eq!(desk.document.text(), "my own document", "after {act:?}");
        desk.chord(&HAT);
        desk.chord(&UNDO);
        assert_eq!(desk.document.text(), "my own document", "after {act:?}");
    }
}

/// A desk whose dictionary also has `KAT/-S`, so that KAT waits, with HAT
/// typed and KAT waiting.
fn desk_with_kat_waiting(name: &str) -> Desk {
    let mut desk = Desk::new(name, "my own document", &system_wide());
    user_dictionary(&desk.model.paths.root, r#"{"KAT/-S": "cats"}"#);
    desk.model.reload_packs();
    desk.model.tick();
    desk.chord(&HAT);
    desk.chord(&KAT);
    assert_eq!(desk.document.text(), "my own document hat");
    assert_eq!(desk.model.pending(), ["KAT"]);
    desk
}

#[test]
fn undoing_a_waiting_stroke_sends_no_key_to_the_other_application() {
    let mut desk = desk_with_kat_waiting("desk-undo-waiting");
    let before = desk.document.presses_left.get();
    desk.chord(&UNDO);
    assert_eq!(before - desk.document.presses_left.get(), 0, "key presses sent");
    assert_eq!(desk.document.text(), "my own document hat");
    assert!(desk.model.pending().is_empty());

    desk.chord(&UNDO);
    assert_eq!(before - desk.document.presses_left.get(), 4, "one backspace per character");
    assert_eq!(desk.document.text(), "my own document");
}

#[test]
fn a_stroke_that_waits_while_the_user_types_can_be_undone_but_nothing_before_it() {
    let mut desk = desk_with_kat_waiting("desk-undo-waiting-return");
    desk.play(&[('+', Key::Return), ('-', Key::Return)]);
    assert_eq!(desk.model.pending(), ["KAT"], "no word is lost");
    let before = desk.document.presses_left.get();
    desk.chord(&UNDO);
    assert!(desk.model.pending().is_empty());
    desk.chord(&UNDO);
    assert_eq!(before, desk.document.presses_left.get(), "no key press sent");
}

#[test]
fn undo_stops_at_a_visit_to_another_screen() {
    let mut desk = Desk::new("desk-screen", "", &system_wide());
    desk.chord(&KAT);
    desk.model.navigate(Screen::Settings);
    desk.model.tick();
    desk.model.navigate(Screen::Practice);
    desk.model.tick();
    desk.chord(&UNDO);
    assert_eq!(desk.document.text(), " cat");
}

#[test]
fn a_sentence_after_return_still_starts_with_a_capital() {
    let mut desk = Desk::new("desk-sentence", "", &system_wide());
    let user = desk.model.paths.packs_dir.join("en-beginner/user.json");
    std::fs::write(user, r#"{"KAT": "cat{.}"}"#).unwrap();
    desk.model.reload_packs();
    desk.model.tick();
    desk.chord(&KAT);
    desk.chord(&[Key::Return]);
    desk.chord(&HAT);
    assert_eq!(desk.document.text(), " cat. Hat");
}

#[test]
fn a_word_that_could_not_be_typed_is_not_on_the_page_and_not_undone() {
    let mut desk = Desk::new("desk-refused", "abc", &system_wide());
    desk.chord(&KAT);
    desk.document.presses_left.set(0);
    desk.chord(&HAT);
    assert_eq!(desk.model.output(), " cat");
    assert_eq!(desk.model.typing_status, "injection failed");

    desk.document.presses_left.set(usize::MAX);
    desk.chord(&UNDO);
    assert_eq!(desk.document.text(), "abc", "undo takes back the word before");
    desk.chord(&UNDO);
    assert_eq!(desk.document.text(), "abc");
}

#[test]
fn a_word_typed_in_part_is_shown_in_part_and_undo_stays_away() {
    let mut desk = Desk::new("desk-partial", "abc", &system_wide());
    desk.document.presses_left.set(3);
    desk.chord(&KAT);
    assert_eq!((desk.model.output().as_str(), desk.document.text().as_str()), (" ca", "abc ca"));
    desk.document.presses_left.set(usize::MAX);
    desk.chord(&UNDO);
    assert_eq!(desk.document.text(), "abc ca");
}

#[test]
fn an_undo_that_stops_half_way_leaves_page_and_application_alike() {
    let mut desk = Desk::new("desk-partial-undo", "", &system_wide());
    desk.chord(&KAT);
    desk.document.presses_left.set(2);
    desk.chord(&UNDO);
    assert_eq!((desk.model.output().as_str(), desk.document.text().as_str()), (" c", " c"));
}

#[test]
fn a_capture_problem_does_not_hide_why_a_word_was_not_typed() {
    let dir = profile("model-status", Some(&system_wide()));
    let (capture, grab) = Capture::fake(refused_observer);
    let mut m = Model::new(boot(Paths::at(dir))).with_capture(capture);
    drop(grab);
    m.tick();
    m.tick();
    assert!(m.typing_status.contains("global capture is not running"), "{}", m.typing_status);
    m.typing_status = "injection failed".to_string();
    m.tick();
    assert_eq!(m.typing_status, "injection failed");
}

#[test]
fn a_file_problem_and_a_typing_problem_are_both_on_screen() {
    let settings = system_wide().replace("en-beginner", "gone");
    let (capture, grab) = Capture::fake(refused_observer);
    let mut app = start_with(capture, "both-problems", &settings);
    grab.send("device lost".to_string()).unwrap();
    app.wait_for("global capture is not running: device lost — and watching keys failed too: no display")
        .unwrap();
    let texts = app.screen().texts();
    assert!(texts.iter().any(|t| t.starts_with("The language you chose, “gone”")), "{texts:?}");

    // Of no use where nothing is typed into other applications.
    app.press("text:Learn").unwrap();
    app.wait_for_gone(
        "text:global capture is not running: device lost — and watching keys failed too: no display",
        SETTLE,
    )
    .unwrap();
    assert!(app.screen().texts().iter().any(|t| t.starts_with("The language you chose, “gone”")));
}

/// A stroke that was finished before the switch belongs where it was chorded.
#[test]
fn a_stroke_still_waiting_does_not_follow_into_the_other_application() {
    let mut desk = Desk::new("desk-waiting", "my own document", &returning("Practice"));
    user_dictionary(desk.model.paths.packs_dir.parent().unwrap(), r#"{"KAT/-S": "cats"}"#);
    desk.model.reload_packs();
    chord(&mut desk.model, "KAT");
    assert_eq!(desk.model.pending(), ["KAT"]);
    desk.model.set_mode(Mode::SystemWide);
    assert_eq!(desk.model.output(), "cat");
    desk.model.tick();
    desk.chord(&HAT);
    assert_eq!(desk.document.text(), "my own document hat");

    // Going back, it was meant for the document that has lost the focus.
    desk.chord(&KAT);
    desk.model.set_mode(Mode::InApp);
    assert!(desk.model.pending().is_empty());
    assert_eq!(desk.document.text(), "my own document hat");
}

#[test]
fn undo_is_a_button_only_where_a_click_does_not_take_the_focus() {
    let mut app = start(&profile("undo-here", Some(&returning("Practice"))));
    app.wait_for("recent strokes").unwrap();
    assert_eq!(count(&app, "text:Undo"), 1);

    let (capture, grab) = Capture::fake(refused_observer);
    std::mem::forget(grab);
    let mut app = start_on(capture, "undo-elsewhere");
    app.wait_for("undo with *").unwrap();
    assert_eq!(count(&app, "text:Undo"), 0);
}

/// The longest messages this mode has, a file problem on top, and the smallest
/// window.
#[test]
fn practice_for_other_apps_fits_the_smallest_window() {
    let (capture, grab) = Capture::fake(|_| {
        let (report, failure) = unbounded();
        std::mem::forget(report);
        failure
    });
    let mut app = start_with(capture, "small-elsewhere", &system_wide().replace("en-beginner", "gone"));
    // The window opens at its own default size.
    app.set_viewport(size(px(720.0), px(560.0))).unwrap();
    let reason = "it stopped and could not be started again: no permission to read /dev/input — \
                  add your user to the `input` group and log back in";
    grab.send(reason.to_string()).unwrap();
    let news = format!("keys are not suppressed: {reason}");
    app.wait_for(&news).unwrap();
    let bottom = |b: Bounds<Points>| b.origin.y.0 + b.size.height.0;
    let status_bar = bounds(&app, &format!("text:{news}"));
    assert!(bottom(status_bar) <= 560.0, "{status_bar:?}");
    for part in ["id:page", "id:keyboard", "text:recent strokes"] {
        let b = bounds(&app, part);
        assert!(bottom(b) <= status_bar.origin.y.0, "{part} is at {b:?}, the bar at {status_bar:?}");
    }
    assert!(bounds(&app, "id:page").size.height.0 >= 20.0, "room for a line of text");
}
