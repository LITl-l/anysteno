//! Global keyboard capture for typing into other applications.
//!
//! Two backends, tried in order:
//!
//! * **grab** (`rdev::grab`) — *consumes* the keys it takes, so the focused
//!   application never sees the raw letters. On Linux the keys come from evdev,
//!   below the display server, but rdev 0.5.3 also opens an X display for the
//!   keymap and pointer position, so a Wayland session needs XWayland; on
//!   Windows it is a low-level keyboard hook; on macOS a `CGEventTap`. It needs
//!   permission: read/write on `/dev/input` and `/dev/uinput` (usually the
//!   `input` group) on Linux, Accessibility on macOS.
//! * **listen** (`rdev::listen`) — observe only. Used when grab is unavailable.
//!   The raw letters still reach the focused app alongside the translation, so
//!   the app says so rather than pretending otherwise. On Linux this is XRecord,
//!   so without an X display neither backend runs.
//!
//! Only keys the active pack actually chords are ever consumed. Everything else
//! — Escape, modifiers, Tab, function keys, unbound letters — always passes
//! through, so the keyboard can never be "captured" to the point where the user
//! cannot switch away or quit.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;

use crossbeam_channel::{unbounded, Receiver, Sender, TryRecvError};
use rdev::EventType;
use steno_core::KeyEvent;

use super::keymap::rdev_key_name;

/// How long to let `rdev::grab` fail before believing it is running.
///
/// Grab usually refuses during setup, returning an error almost immediately, and
/// otherwise blocks. There is no success signal to wait for, so the absence of
/// an error is the only evidence available — but it has to be given time to
/// arrive, or the UI would promise suppression and then take it back.
const GRAB_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Decides which physical keys the capture thread consumes.
///
/// Shared with that thread, and read on every keystroke. Every failure mode
/// resolves to "do not consume": a lock that has been poisoned by a panic
/// elsewhere must not be able to swallow the user's keyboard.
#[derive(Debug, Default)]
pub struct Policy {
    keys: RwLock<HashSet<String>>,
    active: AtomicBool,
}

impl Policy {
    pub fn new() -> Self {
        Self::default()
    }

    /// The physical key names the active pack chords.
    pub fn set_keys(&self, keys: HashSet<String>) {
        if let Ok(mut guard) = self.keys.write() {
            *guard = keys;
        }
    }

    /// Whether suppression is wanted at all right now.
    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Relaxed);
    }

    #[cfg_attr(not(feature = "suppress"), allow(dead_code))]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// Should this key be taken from the focused application?
    ///
    /// Only the grab backend consults this, so a build without the `suppress`
    /// feature never calls it — but it stays compiled and tested either way.
    #[cfg_attr(not(feature = "suppress"), allow(dead_code))]
    pub fn consumes(&self, physical: &str) -> bool {
        if !self.is_active() {
            return false;
        }
        // Fail open on a poisoned lock: passing a key through is a harmless
        // annoyance, swallowing one is not.
        match self.keys.read() {
            Ok(keys) => keys.contains(physical),
            Err(_) => false,
        }
    }
}

/// What the UI needs to say about suppression right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Capture has not been started yet (the user hasn't chosen this mode), or
    /// grab has neither failed nor proven itself yet.
    NotStarted,
    /// Raw keys are consumed; only the translation reaches the other app.
    Suppressing,
    /// Raw keys also reach the other app, for this reason.
    Observing(String),
    /// No backend is running, for this reason. Not a kind of `Observing`, which
    /// promises that keystrokes still arrive.
    Unavailable(String),
}

/// A running global capture.
pub struct Capture {
    pub events: Receiver<KeyEvent>,
    pub policy: Arc<Policy>,
    status: Status,
    /// Why the backend in use failed. Its thread owns the only sender, so a
    /// disconnect means the thread has ended.
    failure: Receiver<String>,
    /// Kept so the observing fallback can be started later.
    sender: Sender<KeyEvent>,
    /// A field so that tests can fall back without listening to a real desktop.
    start_observer: fn(Sender<KeyEvent>) -> Receiver<String>,
    started: std::time::Instant,
}

/// Start capturing. Returns immediately; keep calling [`Capture::poll`] for as
/// long as the capture is in use, because a backend can fail at any time.
pub fn spawn() -> Capture {
    let (tx, rx) = unbounded();
    let policy = Arc::new(Policy::new());
    let (failure_tx, failure_rx) = unbounded::<String>();

    {
        let tx = tx.clone();
        let policy = Arc::clone(&policy);
        thread::spawn(move || {
            if let Some(err) = grab_loop(tx, policy) {
                let _ = failure_tx.send(err);
            }
        });
    }

    Capture {
        events: rx,
        policy,
        status: Status::NotStarted,
        failure: failure_rx,
        sender: tx,
        start_observer: observe,
        started: std::time::Instant::now(),
    }
}

impl Capture {
    /// Keep the status true to what the backend is doing. Cheap; intended to
    /// be called on every capture poll.
    pub fn poll(&mut self) {
        let reason = match self.failure.try_recv() {
            Ok(reason) => reason,
            // rdev can return `Ok(())` when its event loop ends, which is no
            // error to rdev but leaves nothing capturing here.
            Err(TryRecvError::Disconnected) => {
                "the capture thread ended without giving a reason".to_string()
            }
            Err(TryRecvError::Empty) => {
                if self.status == Status::NotStarted && self.started.elapsed() >= GRAB_GRACE {
                    self.status = Status::Suppressing;
                }
                return;
            }
        };
        match &self.status {
            // `Suppressing` only means that grab has not failed so far.
            Status::NotStarted | Status::Suppressing => {
                self.failure = (self.start_observer)(self.sender.clone());
                self.status = Status::Observing(reason);
            }
            // Grab's reason stays in front: it is usually the one the user can
            // act on, by granting a permission.
            Status::Observing(grab) => {
                self.status = Status::Unavailable(format!(
                    "{grab} — and watching keys failed too: {reason}"
                ));
            }
            Status::Unavailable(_) => {}
        }
    }

    pub fn status(&self) -> Status {
        self.status.clone()
    }

    /// A capture with no threads behind it, already past the grace period.
    /// The returned sender plays the grab thread: send a reason to refuse, drop
    /// it to end without one.
    #[cfg(test)]
    pub fn fake(start_observer: fn(Sender<KeyEvent>) -> Receiver<String>) -> (Self, Sender<String>) {
        let (sender, events) = unbounded();
        let (grab, failure) = unbounded();
        let capture = Capture {
            events,
            policy: Arc::new(Policy::new()),
            status: Status::NotStarted,
            failure,
            sender,
            start_observer,
            started: std::time::Instant::now() - GRAB_GRACE,
        };
        (capture, grab)
    }
}

/// Start the observe-only backend, used when grab failed. Returns where its own
/// failure will be reported.
fn observe(tx: Sender<KeyEvent>) -> Receiver<String> {
    let (failure_tx, failure_rx) = unbounded();
    thread::spawn(move || {
        let callback = move |event: rdev::Event| forward(&tx, &event);
        if let Err(err) = rdev::listen(callback) {
            let _ = failure_tx.send(describe_listen_error(&format!("{err:?}")));
        }
    });
    failure_rx
}

/// Run `rdev::grab`, which blocks for as long as it is capturing. Returns
/// `Some(reason)` if it failed, `None` if it ended without an error.
fn grab_loop(tx: Sender<KeyEvent>, policy: Arc<Policy>) -> Option<String> {
    #[cfg(feature = "suppress")]
    {
        let callback = move |event: rdev::Event| -> Option<rdev::Event> {
            let name = match event.event_type {
                EventType::KeyPress(key) | EventType::KeyRelease(key) => rdev_key_name(key),
                // Mouse and scroll events are never ours to take.
                _ => return Some(event),
            };
            forward(&tx, &event);
            if policy.consumes(&name) {
                None
            } else {
                Some(event)
            }
        };
        match rdev::grab(callback) {
            Ok(()) => None,
            Err(err) => Some(describe_grab_error(&format!("{err:?}"))),
        }
    }
    #[cfg(not(feature = "suppress"))]
    {
        let _ = (tx, policy);
        Some("this build has the `suppress` feature turned off".to_string())
    }
}

/// Turn rdev's error into something a user can act on.
#[cfg(feature = "suppress")]
fn describe_grab_error(raw: &str) -> String {
    if cfg!(target_os = "linux") {
        if raw.contains("PermissionDenied") || raw.contains("code: 13") {
            return "no permission to read /dev/input — add your user to the `input` group \
                    and log back in"
                .to_string();
        }
        if raw.contains("NotFound") || raw.contains("code: 2") {
            return "no /dev/input devices are visible to this process".to_string();
        }
    }
    if cfg!(target_os = "macos") {
        return "grant anysteno Accessibility permission in System Settings".to_string();
    }
    raw.to_string()
}

/// Turn rdev's error into something a user can act on.
fn describe_listen_error(raw: &str) -> String {
    // rdev reports a missing display as `KeyboardError`, because it opens the
    // keymap first.
    let no_x = ["KeyboardError", "MissingDisplayError", "XRecordExtensionError"];
    if cfg!(target_os = "linux") && no_x.contains(&raw) {
        return "it needs an X11 display (XWayland counts) with the XRecord extension".to_string();
    }
    raw.to_string()
}

fn forward(tx: &Sender<KeyEvent>, event: &rdev::Event) {
    match event.event_type {
        EventType::KeyPress(key) => {
            let _ = tx.send(KeyEvent::down(rdev_key_name(key)));
        }
        EventType::KeyRelease(key) => {
            let _ = tx.send(KeyEvent::up(rdev_key_name(key)));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy_with(keys: &[&str]) -> Policy {
        let p = Policy::new();
        p.set_keys(keys.iter().map(|k| k.to_string()).collect());
        p
    }

    #[test]
    fn nothing_is_consumed_while_inactive() {
        let p = policy_with(&["KeyS"]);
        assert!(!p.consumes("KeyS"));
    }

    #[test]
    fn active_policy_consumes_only_its_own_keys() {
        let p = policy_with(&["KeyS", "KeyT"]);
        p.set_active(true);
        assert!(p.consumes("KeyS"));
        assert!(p.consumes("KeyT"));
        assert!(!p.consumes("KeyZ"));
    }

    /// The escape hatch: keys anysteno does not chord must always reach the
    /// system, or a user could not switch away from a misbehaving capture.
    #[test]
    fn control_keys_always_pass_through() {
        let p = policy_with(&["KeyS"]);
        p.set_active(true);
        for key in ["Escape", "Tab", "ControlLeft", "Alt", "MetaLeft", "F4"] {
            assert!(!p.consumes(key), "{key} must never be consumed");
        }
    }

    #[test]
    fn deactivating_releases_every_key() {
        let p = policy_with(&["KeyS"]);
        p.set_active(true);
        assert!(p.consumes("KeyS"));
        p.set_active(false);
        assert!(!p.consumes("KeyS"));
    }

    #[test]
    fn changing_pack_changes_what_is_consumed() {
        let p = policy_with(&["KeyS"]);
        p.set_active(true);
        assert!(p.consumes("KeyS"));
        p.set_keys(["KeyQ".to_string()].into_iter().collect());
        assert!(!p.consumes("KeyS"));
        assert!(p.consumes("KeyQ"));
    }

    #[test]
    fn an_empty_policy_consumes_nothing() {
        let p = Policy::new();
        p.set_active(true);
        assert!(!p.consumes("KeyS"));
    }

    /// A panic elsewhere in the process poisons the lock. The capture thread
    /// must keep passing keys through rather than swallow them.
    #[test]
    fn a_poisoned_lock_fails_open() {
        let p = Arc::new(policy_with(&["KeyS"]));
        p.set_active(true);
        let poisoner = Arc::clone(&p);
        let _ = thread::spawn(move || {
            let _guard = poisoner.keys.write().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(p.keys.is_poisoned());
        assert!(!p.consumes("KeyS"), "must fail open when the lock is poisoned");
    }

    // --- what the user is told about the backend ----------------------------

    const DENIED: &str = "no permission to read /dev/input";

    fn healthy_observer(_: Sender<KeyEvent>) -> Receiver<String> {
        let (report, failure) = unbounded();
        // Dropping the sender would say that the observer has ended.
        std::mem::forget(report);
        failure
    }

    fn refused_observer(_: Sender<KeyEvent>) -> Receiver<String> {
        let (report, failure) = unbounded();
        report.send("no X11 display".to_string()).unwrap();
        failure
    }

    fn silently_ended_observer(_: Sender<KeyEvent>) -> Receiver<String> {
        unbounded().1
    }

    fn polled(capture: &mut Capture) -> Status {
        capture.poll();
        capture.status()
    }

    #[test]
    fn suppression_is_not_claimed_until_grab_had_time_to_refuse() {
        let (mut capture, _grab) = Capture::fake(healthy_observer);
        capture.started = std::time::Instant::now();
        assert_eq!(polled(&mut capture), Status::NotStarted);
    }

    #[test]
    fn a_grab_that_does_not_refuse_is_reported_as_suppressing() {
        let (mut capture, _grab) = Capture::fake(healthy_observer);
        assert_eq!(polled(&mut capture), Status::Suppressing);
        assert_eq!(polled(&mut capture), Status::Suppressing);
    }

    #[test]
    fn an_immediate_refusal_is_reported_with_its_reason() {
        let (mut capture, grab) = Capture::fake(healthy_observer);
        grab.send(DENIED.to_string()).unwrap();
        assert_eq!(polled(&mut capture), Status::Observing(DENIED.to_string()));
        drop(grab);
        assert_eq!(
            polled(&mut capture),
            Status::Observing(DENIED.to_string()),
            "a working observer stays reported as observing"
        );
    }

    #[test]
    fn a_refusal_after_the_grace_period_withdraws_the_suppression_claim() {
        let (mut capture, grab) = Capture::fake(healthy_observer);
        assert_eq!(polled(&mut capture), Status::Suppressing);
        grab.send(DENIED.to_string()).unwrap();
        assert_eq!(polled(&mut capture), Status::Observing(DENIED.to_string()));
    }

    #[test]
    fn a_grab_that_ends_without_an_error_is_not_reported_as_suppressing() {
        for already_suppressing in [false, true] {
            let (mut capture, grab) = Capture::fake(healthy_observer);
            if already_suppressing {
                assert_eq!(polled(&mut capture), Status::Suppressing);
            }
            drop(grab);
            let status = polled(&mut capture);
            assert!(matches!(status, Status::Observing(_)), "{status:?}");
        }
    }

    #[test]
    fn a_refused_observer_is_reported_with_both_reasons() {
        let (mut capture, grab) = Capture::fake(refused_observer);
        grab.send(DENIED.to_string()).unwrap();
        capture.poll();
        let status = polled(&mut capture);
        let Status::Unavailable(reason) = &status else {
            panic!("nothing is captured, but the status is {status:?}");
        };
        assert!(reason.contains(DENIED), "{reason}");
        assert!(reason.contains("no X11 display"), "{reason}");
        assert_eq!(polled(&mut capture), status, "the reason survives later polls");
    }

    #[test]
    fn an_observer_that_ends_without_an_error_is_reported_too() {
        let (mut capture, grab) = Capture::fake(silently_ended_observer);
        grab.send(DENIED.to_string()).unwrap();
        capture.poll();
        let status = polled(&mut capture);
        assert!(
            matches!(&status, Status::Unavailable(reason) if reason.contains(DENIED)),
            "{status:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_x_display_is_named_rather_than_shown_as_an_rdev_error() {
        let raw = format!("{:?}", rdev::ListenError::KeyboardError);
        assert!(describe_listen_error(&raw).contains("X11 display"));
    }
}
