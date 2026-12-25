//! Translate OS-specific key identifiers into the platform-neutral names that
//! `steno-core` layouts use (`"KeyA"`, `"SemiColon"`, `"Quote"`, ...).
//!
//! Two sources need mapping:
//!   * `rdev` — global capture for system-wide mode. Its `Key` enum's `Debug`
//!     names already match our convention, so we reuse them directly.
//!   * nsh — the in-app window's own key events.

/// Name for an rdev key. rdev's `Debug` output (`KeyA`, `SemiColon`, ...) is
/// exactly the convention our layouts use.
pub fn rdev_key_name(key: rdev::Key) -> String {
    format!("{key:?}")
}

/// Layout name for an nsh key event, or `None` for keys anysteno never chords.
/// Only the main block and the number row are mapped; extend as needed.
///
/// `code` is the physical key in the DOM's `KeyboardEvent.code` spelling,
/// which every nsh desktop backend reports. It is what chording must use: a
/// steno layout is about *where* a key is, not what the active keyboard
/// layout prints on it. A source with no physical identity reports `""`
/// (synthetic input, GPUI); only then does the printed `key` decide, read as
/// the US key that prints it.
pub fn nsh_key_name(code: &str, key: &str) -> Option<&'static str> {
    if code.is_empty() {
        logical_key_name(key)
    } else {
        physical_key_name(code)
    }
}

/// Whether `name` is one [`nsh_key_name`] can return, so that a layout using it
/// can be played in anysteno's own window.
pub fn is_layout_name(name: &str) -> bool {
    let digit = name.strip_prefix("Num").map(|n| format!("Digit{n}"));
    let code = match name {
        "SemiColon" => "Semicolon",
        "LeftBracket" => "BracketLeft",
        "RightBracket" => "BracketRight",
        "BackSlash" => "Backslash",
        "Dot" => "Period",
        same => digit.as_deref().unwrap_or(same),
    };
    physical_key_name(code) == Some(name)
}

fn physical_key_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "KeyA" => "KeyA",
        "KeyB" => "KeyB",
        "KeyC" => "KeyC",
        "KeyD" => "KeyD",
        "KeyE" => "KeyE",
        "KeyF" => "KeyF",
        "KeyG" => "KeyG",
        "KeyH" => "KeyH",
        "KeyI" => "KeyI",
        "KeyJ" => "KeyJ",
        "KeyK" => "KeyK",
        "KeyL" => "KeyL",
        "KeyM" => "KeyM",
        "KeyN" => "KeyN",
        "KeyO" => "KeyO",
        "KeyP" => "KeyP",
        "KeyQ" => "KeyQ",
        "KeyR" => "KeyR",
        "KeyS" => "KeyS",
        "KeyT" => "KeyT",
        "KeyU" => "KeyU",
        "KeyV" => "KeyV",
        "KeyW" => "KeyW",
        "KeyX" => "KeyX",
        "KeyY" => "KeyY",
        "KeyZ" => "KeyZ",
        "Semicolon" => "SemiColon",
        "Quote" => "Quote",
        "BracketLeft" => "LeftBracket",
        "BracketRight" => "RightBracket",
        "Backslash" => "BackSlash",
        "Comma" => "Comma",
        "Period" => "Dot",
        "Slash" => "Slash",
        "Minus" => "Minus",
        "Equal" => "Equal",
        "Digit1" => "Num1",
        "Digit2" => "Num2",
        "Digit3" => "Num3",
        "Digit4" => "Num4",
        "Digit5" => "Num5",
        "Digit6" => "Num6",
        "Digit7" => "Num7",
        "Digit8" => "Num8",
        "Digit9" => "Num9",
        "Digit0" => "Num0",
        _ => return None,
    })
}

fn logical_key_name(key: &str) -> Option<&'static str> {
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    if c.is_ascii_alphabetic() {
        return Some(LETTERS[(c.to_ascii_uppercase() as u8 - b'A') as usize]);
    }
    Some(match c {
        ';' | ':' => "SemiColon",
        '\'' | '"' => "Quote",
        '[' | '{' => "LeftBracket",
        ']' | '}' => "RightBracket",
        '\\' | '|' => "BackSlash",
        ',' | '<' => "Comma",
        '.' | '>' => "Dot",
        '/' | '?' => "Slash",
        '-' | '_' => "Minus",
        '=' | '+' => "Equal",
        '1' | '!' => "Num1",
        '2' | '@' => "Num2",
        '3' | '#' => "Num3",
        '4' | '$' => "Num4",
        '5' | '%' => "Num5",
        '6' | '^' => "Num6",
        '7' | '&' => "Num7",
        '8' | '*' => "Num8",
        '9' | '(' => "Num9",
        '0' | ')' => "Num0",
        _ => return None,
    })
}

/// Whether an nsh key event is the space bar (which settles pending strokes).
pub fn is_space(code: &str, key: &str) -> bool {
    code == "Space" || (code.is_empty() && key == " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_codes_win_over_the_printed_key() {
        // AZERTY: the key at QWERTY's A prints "q" but is still KeyA.
        assert_eq!(nsh_key_name("KeyA", "q"), Some("KeyA"));
        assert_eq!(nsh_key_name("Semicolon", "m"), Some("SemiColon"));
        assert_eq!(nsh_key_name("BracketLeft", "["), Some("LeftBracket"));
        assert_eq!(nsh_key_name("Period", "."), Some("Dot"));
    }

    #[test]
    fn printed_key_is_used_only_without_a_code() {
        assert_eq!(nsh_key_name("", "s"), Some("KeyS"));
        assert_eq!(nsh_key_name("", "S"), Some("KeyS"));
        assert_eq!(nsh_key_name("", ";"), Some("SemiColon"));
        assert_eq!(nsh_key_name("", "Enter"), None);
    }

    /// A layout has to mean the same keys in both modes.
    #[test]
    fn the_number_row_has_the_names_global_capture_reports() {
        use rdev::Key::*;
        let row = [
            (Num1, "Digit1", "1!"),
            (Num2, "Digit2", "2@"),
            (Num3, "Digit3", "3#"),
            (Num4, "Digit4", "4$"),
            (Num5, "Digit5", "5%"),
            (Num6, "Digit6", "6^"),
            (Num7, "Digit7", "7&"),
            (Num8, "Digit8", "8*"),
            (Num9, "Digit9", "9("),
            (Num0, "Digit0", "0)"),
            (Minus, "Minus", "-_"),
            (Equal, "Equal", "=+"),
        ];
        for (key, code, printed) in row {
            let name = rdev_key_name(key);
            assert_eq!(nsh_key_name(code, ""), Some(name.as_str()));
            for c in printed.chars() {
                assert_eq!(nsh_key_name("", &c.to_string()), Some(name.as_str()), "{c}");
            }
            assert!(is_layout_name(&name), "{name}");
        }
    }

    #[test]
    fn every_name_a_key_can_have_is_a_layout_name() {
        for c in ('!'..='~').map(String::from) {
            assert!(nsh_key_name("", &c).is_none_or(is_layout_name), "{c}");
        }
        for name in ["Semicolon", "KeyÉ", "Qoute", "Digit1", "Num", "Num10", ""] {
            assert!(!is_layout_name(name), "{name:?}");
        }
    }

    #[test]
    fn non_chording_keys_are_ignored() {
        assert_eq!(nsh_key_name("Enter", "Enter"), None);
        assert_eq!(nsh_key_name("ShiftLeft", "Shift"), None);
        assert!(is_space("Space", " "));
        assert!(is_space("", " "));
        assert!(!is_space("KeyA", "a"));
    }
}
