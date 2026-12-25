//! Keeps the user's key presses and anysteno's typing apart.
//!
//! The two run on different threads and meet in the focused application. Text
//! typed while Ctrl is down is a row of shortcuts, and a shortcut that
//! overtakes the word chorded before it acts on half a word.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a key press may wait for text chorded before it.
///
/// Off Linux it must not wait at all. A Windows hook that waits for
/// `SendInput` waits for itself, because the system passes injected keys
/// through the same hook, and macOS disables an event tap that is slow to
/// answer.
pub const PATIENCE: Duration = if cfg!(target_os = "linux") {
    Duration::from_secs(1)
} else {
    Duration::ZERO
};

/// How long after the last typed key the observer can still hear it.
const ECHO: Duration = if cfg!(target_os = "linux") {
    Duration::from_millis(30)
} else {
    Duration::ZERO
};

#[derive(Debug, Default)]
struct State {
    modifier: bool,
    /// Captured events the app has not acted on yet.
    pending: usize,
    typing: bool,
    typed_at: Option<Instant>,
    /// A key press ran out of patience and nothing has moved since. Without
    /// this, an app that hangs would slow down every later key press.
    stalled: bool,
}

#[derive(Debug, Default)]
pub struct Gate {
    state: Mutex<State>,
    moved: Condvar,
}

impl Gate {
    /// A panic elsewhere must not cost the user their keyboard, and every
    /// field is valid on its own, so a poisoned lock is used as it is.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // --- the capture thread -------------------------------------------------

    /// An event is on its way to the app.
    pub fn sent(&self) {
        self.state().pending += 1;
    }

    /// Hold a key press back until the text chorded before it has been typed,
    /// but no longer than `patience`.
    pub fn wait_for_text(&self, patience: Duration) {
        let state = self.state();
        if state.stalled || patience.is_zero() {
            return;
        }
        let (mut state, wait) = self
            .moved
            .wait_timeout_while(state, patience, |s| s.pending > 0 || s.typing)
            .unwrap_or_else(PoisonError::into_inner);
        state.stalled = wait.timed_out();
    }

    /// Whether a modifier is physically down.
    pub fn set_modifier(&self, held: bool) {
        self.state().modifier = held;
    }

    /// Whether a key press heard now may be one that anysteno typed. Only for
    /// backends that hear those, which the Linux grab does not.
    pub fn is_echo(&self) -> bool {
        let state = self.state();
        state.typing || state.typed_at.is_some_and(|at| at.elapsed() < ECHO)
    }

    // --- the app ------------------------------------------------------------

    /// The app has acted on one event, typing included.
    pub fn done(&self) {
        let mut state = self.state();
        state.pending = state.pending.saturating_sub(1);
        state.stalled = false;
        self.moved.notify_all();
    }

    /// Run `press`, which types one key, unless a modifier is down.
    pub fn type_key<R>(&self, press: impl FnOnce() -> R) -> Option<R> {
        {
            let mut state = self.state();
            if state.modifier {
                return None;
            }
            state.typing = true;
        }
        let result = press();
        let mut state = self.state();
        state.typing = false;
        state.typed_at = Some(Instant::now());
        self.moved.notify_all();
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    const LONG: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(30);

    #[test]
    fn nothing_is_typed_while_a_modifier_is_down() {
        let gate = Gate::default();
        gate.set_modifier(true);
        assert_eq!(gate.type_key(|| panic!("typed")), None::<()>);
        gate.set_modifier(false);
        assert_eq!(gate.type_key(|| 1), Some(1));
    }

    #[test]
    fn a_key_press_waits_for_the_text_chorded_before_it() {
        let gate = Arc::new(Gate::default());
        gate.sent();
        let app = {
            let gate = Arc::clone(&gate);
            thread::spawn(move || {
                thread::sleep(SHORT);
                gate.type_key(|| ());
                let typed = Instant::now();
                gate.done();
                typed
            })
        };
        gate.wait_for_text(LONG);
        let released = Instant::now();
        assert!(app.join().unwrap() <= released);
    }

    #[test]
    fn a_key_press_with_nothing_to_wait_for_goes_straight_through() {
        let started = Instant::now();
        Gate::default().wait_for_text(LONG);
        assert!(started.elapsed() < LONG / 2);
    }

    /// An app that hangs may cost one wait, not one per key.
    #[test]
    fn an_app_that_hangs_delays_only_one_key_press() {
        let gate = Gate::default();
        gate.sent();
        gate.wait_for_text(SHORT);
        let started = Instant::now();
        gate.wait_for_text(LONG);
        assert!(started.elapsed() < LONG / 2);
        gate.done();
        gate.sent();
        let started = Instant::now();
        gate.wait_for_text(SHORT);
        assert!(started.elapsed() >= SHORT, "it works again, so waiting does too");
    }

    #[test]
    fn keys_typed_by_anysteno_are_recognised_as_its_own() {
        let gate = Gate::default();
        assert!(!gate.is_echo());
        assert_eq!(gate.type_key(|| gate.is_echo()), Some(true));
    }
}
