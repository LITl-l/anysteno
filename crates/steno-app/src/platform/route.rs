//! Where each captured key event goes: into a chord, or to the focused
//! application. Pure, so that the rules a wrong answer to which would lose the
//! user's text can be tested without a keyboard.
//!
//! Two rules decide everything:
//!
//! * A key pressed while a modifier is down belongs to the application. Shift
//!   counts as one: it is never part of a chord, and an application capitalises
//!   whatever is typed while it is held, so a chord under Shift would write
//!   text that anysteno's own page does not have. Plover does the same.
//! * A key-up follows its key-down, whatever has changed in between, because an
//!   application that sees only one of the two is left with a stuck key.

use std::collections::HashMap;

/// What the capture thread tells the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Captured {
    /// A chord key went down.
    Down(String),
    /// A chord key came up.
    Up(String),
    /// The chord in progress is void: its keys were taken, but a modifier
    /// joined them, so what the user meant is not a stroke. Implies `Passed`.
    Voided,
    /// The focused application was given something other than anysteno's text.
    /// The cursor, the text or the focus may have changed.
    Passed,
}

/// What to do with one key event.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Keep the event from the focused application.
    pub take: bool,
    /// The application is about to act on a new key press.
    pub app_acts: bool,
    pub report: Option<Captured>,
    /// This key-up belongs to a press from before the capture began. The
    /// display server saw that press on the device the grab has taken away
    /// since, so passing the key-up on does not reach it.
    pub stuck: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    App,
    Chord,
    /// Taken for a chord that has been voided since.
    Void,
    /// Down since before the capture began, so the application has it.
    Before,
}

/// Follows every key that is down.
#[derive(Debug, Default)]
pub struct Router {
    down: HashMap<String, Route>,
}

impl Router {
    /// A key that was already down when the capture began.
    pub fn already_down(&mut self, name: &str) {
        self.down.insert(name.to_string(), Route::Before);
    }

    /// Route one event. `chords` is whether the key is one the active pack
    /// chords, and only matters for a key that was not down already.
    pub fn key(&mut self, name: &str, pressed: bool, chords: bool) -> Verdict {
        if !pressed {
            return self.release(name);
        }
        if let Some(&route) = self.down.get(name) {
            // Auto-repeat, which must not turn a shortcut's key into a chord
            // key once the modifier is let go.
            return Verdict {
                take: matches!(route, Route::Chord | Route::Void),
                ..Verdict::default()
            };
        }
        let route = if is_modifier(name) || !chords || self.modifier_held() {
            Route::App
        } else if self.down.values().any(|r| *r == Route::Void) {
            Route::Void
        } else {
            Route::Chord
        };
        self.down.insert(name.to_string(), route);
        let report = match route {
            Route::Chord => Some(Captured::Down(name.to_string())),
            Route::App if is_modifier(name) && self.void_chord() => Some(Captured::Voided),
            Route::App => Some(Captured::Passed),
            Route::Void | Route::Before => None,
        };
        Verdict {
            take: route != Route::App,
            app_acts: route == Route::App,
            report,
            stuck: false,
        }
    }

    fn release(&mut self, name: &str) -> Verdict {
        match self.down.remove(name) {
            Some(Route::Chord) => Verdict {
                take: true,
                report: Some(Captured::Up(name.to_string())),
                ..Verdict::default()
            },
            Some(Route::Void) => Verdict {
                take: true,
                ..Verdict::default()
            },
            Some(Route::App) => Verdict::default(),
            Some(Route::Before) | None => Verdict {
                stuck: true,
                ..Verdict::default()
            },
        }
    }

    /// Whether anything typed now would arrive as a shortcut or in capitals.
    pub fn modifier_held(&self) -> bool {
        self.down.keys().any(|name| is_modifier(name))
    }

    /// Returns whether there was a chord to void.
    fn void_chord(&mut self) -> bool {
        let mut any = false;
        for route in self.down.values_mut() {
            if *route == Route::Chord {
                *route = Route::Void;
                any = true;
            }
        }
        any
    }
}

/// `AltGr` is the right Alt key; rdev has no other name for it.
fn is_modifier(name: &str) -> bool {
    matches!(
        name,
        "ControlLeft"
            | "ControlRight"
            | "Alt"
            | "AltGr"
            | "MetaLeft"
            | "MetaRight"
            | "ShiftLeft"
            | "ShiftRight"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODIFIERS: [&str; 8] = [
        "ControlLeft",
        "ControlRight",
        "Alt",
        "AltGr",
        "MetaLeft",
        "MetaRight",
        "ShiftLeft",
        "ShiftRight",
    ];

    /// Plays `+Key` / `-Key` events; every key but the modifiers and Space is
    /// one the pack chords. Returns the events the application saw and the
    /// strokes, each stroke as the keys that went down in it.
    fn play(router: &mut Router, events: &str) -> (String, Vec<String>) {
        let (mut app, mut strokes) = (Vec::new(), Vec::new());
        let (mut held, mut chord) = (0, String::new());
        for event in events.split_whitespace() {
            let (pressed, name) = (event.starts_with('+'), &event[1..]);
            let chords = !is_modifier(name) && name != "Space";
            let verdict = router.key(name, pressed, chords);
            if !verdict.take {
                app.push(event);
            }
            match verdict.report {
                Some(Captured::Down(key)) => {
                    held += 1;
                    chord.push_str(&key);
                }
                Some(Captured::Up(_)) => {
                    held -= 1;
                    if held == 0 {
                        strokes.push(std::mem::take(&mut chord));
                    }
                }
                Some(Captured::Voided) => {
                    held = 0;
                    chord.clear();
                }
                Some(Captured::Passed) | None => {}
            }
        }
        (app.join(" "), strokes)
    }

    fn played(events: &str) -> (String, Vec<String>) {
        play(&mut Router::default(), events)
    }

    #[test]
    fn a_chord_is_taken_whole_and_reported() {
        assert_eq!(played("+S +C +P -S -C -P"), (String::new(), vec!["SCP".into()]));
    }

    #[test]
    fn a_shortcut_reaches_the_application_as_pressed_and_is_no_stroke() {
        for m in MODIFIERS {
            for shortcut in [
                format!("+{m} +C -C -{m}"),
                // The modifier let go first.
                format!("+{m} +C -{m} -C"),
                format!("+{m} +C -C +V -V -{m}"),
            ] {
                assert_eq!(played(&shortcut), (shortcut.clone(), vec![]), "{shortcut}");
            }
        }
    }

    #[test]
    fn one_of_two_modifiers_let_go_still_leaves_one_held() {
        let events = "+ControlLeft +ShiftRight -ShiftRight +C -C -ControlLeft";
        assert_eq!(played(events), (events.to_string(), vec![]));
    }

    #[test]
    fn a_modifier_in_the_middle_of_a_chord_voids_it() {
        for m in MODIFIERS {
            // C was taken before the modifier came, so its key-up is too.
            let (app, strokes) = played(&format!("+S +{m} +C -S -C -{m}"));
            assert_eq!((app, strokes), (format!("+{m} +C -C -{m}"), vec![]), "{m}");
        }
    }

    #[test]
    fn keys_joining_a_voided_chord_do_not_start_a_new_one() {
        let (app, strokes) = played("+S +Alt -Alt +C -S -C");
        assert_eq!((app.as_str(), strokes), ("+Alt -Alt", vec![]));
    }

    #[test]
    fn chording_resumes_after_a_shortcut() {
        let (app, strokes) = played("+ControlLeft +C -C -ControlLeft +S +C -S -C");
        assert_eq!(app, "+ControlLeft +C -C -ControlLeft");
        assert_eq!(strokes, ["SC"]);
    }

    /// Auto-repeat goes on after the modifier is let go.
    #[test]
    fn a_shortcuts_key_does_not_become_a_chord_key_by_repeating() {
        let events = "+ControlLeft +Z -ControlLeft +Z +Z -Z";
        assert_eq!(played(events), (events.to_string(), vec![]));
        assert_eq!(played("+S +S +S -S"), (String::new(), vec!["S".into()]));
    }

    #[test]
    fn a_key_up_follows_its_key_down_when_the_policy_changes_in_between() {
        let mut router = Router::default();
        assert!(router.key("KeyS", true, true).take);
        assert!(router.key("KeyS", false, false).take, "taken before, taken now");
        assert!(!router.key("KeyS", true, false).take);
        assert!(!router.key("KeyS", false, true).take, "passed before, passed now");
    }

    #[test]
    fn only_a_new_press_makes_the_application_act() {
        let mut router = Router::default();
        assert!(router.key("Space", true, false).app_acts);
        assert!(!router.key("Space", true, false).app_acts, "auto-repeat");
        assert!(!router.key("Space", false, false).app_acts);
        assert!(!router.key("KeyS", true, true).app_acts, "a chord key");
    }

    #[test]
    fn a_key_up_without_a_key_down_is_passed_on_as_stuck() {
        let verdict = Router::default().key("KeyC", false, true);
        assert!(!verdict.take && verdict.stuck);
    }

    #[test]
    fn a_modifier_down_since_before_the_capture_counts_until_it_comes_up() {
        let mut router = Router::default();
        router.already_down("ControlLeft");
        assert!(!router.key("KeyC", true, true).take);
        assert!(!router.key("KeyC", false, true).take);
        assert!(router.modifier_held());
        assert!(router.key("ControlLeft", false, false).stuck);
        assert!(router.key("KeyC", true, true).take);
    }

    /// Any sequence of events, with keys pressed again and again while down.
    #[test]
    fn no_sequence_splits_a_key_down_from_its_key_up() {
        let names = ["S", "C", "P", "Space", "ControlLeft", "ShiftLeft", "AltGr"];
        let mut seed = 1_u32;
        for _ in 0..2_000 {
            let mut router = Router::default();
            let mut taken = HashMap::new();
            for _ in 0..40 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let name = names[(seed >> 16) as usize % names.len()];
                let pressed = seed >> 30 != 0;
                let modifier = router.modifier_held();
                let verdict = router.key(name, pressed, name.len() == 1);
                if pressed {
                    let first = *taken.entry(name).or_insert(verdict.take);
                    assert_eq!(verdict.take, first);
                    if let Some(Captured::Down(_)) = verdict.report {
                        assert!(!modifier, "a chord key under a modifier");
                    }
                } else {
                    assert_eq!(verdict.take, taken.remove(name).unwrap_or(false));
                }
            }
        }
    }
}
