//! Text injection into the focused application (system-wide mode).
//!
//! Wraps `enigo` so the rest of the app deals only in formatter edits.
//! Construction can fail (e.g. missing macOS Accessibility permission or no
//! display); callers surface that instead of crashing.

use std::sync::Arc;

use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use steno_core::Output;

use super::gate::Gate;

/// One key press as the focused application should see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Char(char),
    Return,
    Tab,
    Backspace,
}

/// Performs one [`Press`]. A closure so that tests can type into a string
/// instead of whatever has the focus on the machine that runs them.
type Keys = Box<dyn FnMut(Press) -> anyhow::Result<()>>;

/// An edit that was only carried out in part, or not at all.
#[derive(Debug, PartialEq, Eq)]
pub struct Partial {
    /// How many key presses went through.
    pub sent: usize,
    pub reason: String,
}

impl Partial {
    /// What `edit` made of `before` until it stopped.
    pub fn result(&self, before: &str, edit: &Output) -> String {
        let deleted = self.sent.min(edit.backspaces);
        let kept = before.chars().count().saturating_sub(deleted);
        let typed = self.sent - deleted;
        before
            .chars()
            .take(kept)
            .chain(edit.text.chars().take(typed))
            .collect()
    }
}

pub struct Injector {
    keys: Keys,
    gate: Arc<Gate>,
}

impl Injector {
    pub fn new(gate: Arc<Gate>) -> anyhow::Result<Self> {
        let mut enigo = Enigo::new(&Settings::default())
            .map_err(|e| anyhow::anyhow!("cannot access keyboard output: {e}"))?;
        let keys = Box::new(move |press| perform(&mut enigo, press));
        Ok(Self::with_keys(keys, gate))
    }

    pub fn with_keys(keys: Keys, gate: Arc<Gate>) -> Self {
        Self { keys, gate }
    }

    /// Make the focused application follow a formatter edit.
    ///
    /// Stops for good at a modifier key instead of waiting for it to be let go:
    /// by then the shortcut may have selected the user's text or moved to
    /// another window, and the rest of the edit would land there.
    pub fn send(&mut self, edit: &Output) -> Result<(), Partial> {
        for (sent, press) in presses(edit).enumerate() {
            let reason = match self.gate.type_key(|| (self.keys)(press)) {
                Some(Ok(())) => continue,
                Some(Err(e)) => e.to_string(),
                None => format!("typing stopped: {MODIFIER}"),
            };
            return Err(Partial { sent, reason });
        }
        Ok(())
    }
}

const MODIFIER: &str = "Ctrl, Alt, Super or Shift was held down";

/// The key presses that perform `edit`.
fn presses(edit: &Output) -> impl Iterator<Item = Press> + '_ {
    let typed = edit.text.chars().map(|c| match c {
        // As characters these become keysyms such as Linefeed, which no
        // keyboard has and GTK ignores.
        '\n' => Press::Return,
        '\t' => Press::Tab,
        c => Press::Char(c),
    });
    std::iter::repeat_n(Press::Backspace, edit.backspaces).chain(typed)
}

fn perform(enigo: &mut Enigo, press: Press) -> anyhow::Result<()> {
    let result = match press {
        Press::Char(c) => {
            #[cfg(target_os = "linux")]
            enigo.set_delay(key_delay_ms(c));
            enigo.text(c.encode_utf8(&mut [0; 4]))
        }
        Press::Return => enigo.key(Key::Return, Direction::Click),
        Press::Tab => enigo.key(Key::Tab, Direction::Click),
        Press::Backspace => enigo.key(Key::Backspace, Direction::Click),
    };
    result.map_err(|e| anyhow::anyhow!("injection failed: {e}"))
}

/// Milliseconds one character takes on X11.
///
/// libxdo types a character the keyboard layout lacks by binding it to a spare
/// key and taking the binding away after half this time. An application that
/// looks the key up later than that sees nothing, or the next character.
#[cfg(target_os = "linux")]
fn key_delay_ms(c: char) -> u32 {
    if c.is_ascii() {
        12
    } else {
        60
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn edit(backspaces: usize, text: &str) -> Output {
        Output {
            backspaces,
            text: text.to_string(),
        }
    }

    /// An injector that types into the returned list, and `on_press`, which
    /// runs after every key.
    fn typist(
        gate: &Arc<Gate>,
        on_press: impl Fn(usize) + 'static,
    ) -> (Injector, Rc<RefCell<Vec<Press>>>) {
        let typed = Rc::new(RefCell::new(Vec::new()));
        let keys = {
            let typed = Rc::clone(&typed);
            Box::new(move |press| {
                typed.borrow_mut().push(press);
                on_press(typed.borrow().len());
                Ok(())
            })
        };
        (Injector::with_keys(keys, Arc::clone(gate)), typed)
    }

    #[test]
    fn typing_stops_at_a_modifier_and_does_not_resume() {
        let gate = Arc::new(Gate::default());
        let (mut injector, typed) = typist(&gate, {
            let gate = Arc::clone(&gate);
            move |count| gate.set_modifier(count == 2)
        });
        let partial = injector.send(&edit(0, " cat")).unwrap_err();
        assert!(partial.reason.contains("Ctrl"), "{}", partial.reason);
        assert_eq!(partial.sent, 2);
        assert_eq!(*typed.borrow(), [Press::Char(' '), Press::Char('c')]);

        gate.set_modifier(false);
        injector.send(&edit(1, "")).unwrap();
        assert_eq!(typed.borrow().last(), Some(&Press::Backspace));
        assert_eq!(typed.borrow().len(), 3, "the rest of the word is not typed later");
    }

    #[test]
    fn a_partial_edit_leaves_what_was_sent() {
        let after = |sent| {
            let reason = String::new();
            Partial { sent, reason }.result("漢字 cat", &edit(3, "new"))
        };
        assert_eq!(after(0), "漢字 cat");
        assert_eq!(after(2), "漢字 c");
        assert_eq!(after(3), "漢字 ");
        assert_eq!(after(5), "漢字 ne");
    }

    #[test]
    fn newline_and_tab_are_typed_as_the_keys_that_make_them() {
        assert_eq!(
            presses(&edit(1, "a\n\tb")).collect::<Vec<_>>(),
            [
                Press::Backspace,
                Press::Char('a'),
                Press::Return,
                Press::Tab,
                Press::Char('b'),
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_characters_a_layout_may_lack_are_typed_slowly() {
        for c in [' ', 'a', 'Z', '7', '~'] {
            assert_eq!(key_delay_ms(c), 12, "{c:?}");
        }
        for c in ['é', 'か', '漢'] {
            assert!(key_delay_ms(c) > 12, "{c:?}");
        }
    }
}
