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
/// Only the keys used by the shipped layouts are mapped; extend as needed.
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

    #[test]
    fn non_chording_keys_are_ignored() {
        assert_eq!(nsh_key_name("Enter", "Enter"), None);
        assert_eq!(nsh_key_name("ShiftLeft", "Shift"), None);
        assert!(is_space("Space", " "));
        assert!(is_space("", " "));
        assert!(!is_space("KeyA", "a"));
    }
}
