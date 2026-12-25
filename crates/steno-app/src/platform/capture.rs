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
//! Only keys the active pack actually chords are ever consumed, and only while no
//! modifier is down. Everything else — Escape, modifiers, shortcuts, Tab,
//! function keys, unbound letters — passes through, so the keyboard can never be
//! "captured" to the point where the user cannot switch away or quit. The rules
//! are in [`route`](super::route).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender, TryRecvError};
use rdev::EventType;

use super::devices;
use super::gate::{Gate, PATIENCE};
use super::keymap::rdev_key_name;
use super::route::{Captured, Router, Verdict};

/// How long to let `rdev::grab` fail before believing it is running.
///
/// Grab usually refuses during setup, returning an error almost immediately, and
/// otherwise blocks. There is no success signal to wait for, so the absence of
/// an error is the only evidence available — but it has to be given time to
/// arrive, or the UI would promise suppression and then take it back.
const GRAB_GRACE: Duration = Duration::from_millis(1500);

/// Pauses before each restart of a grab that ended. The first has to outlast
/// udev, which makes a new device readable only a moment after it appears.
const RESTART_DELAYS: [Duration; 5] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// Whether a grab that ended is worth starting again.
///
/// rdev's Linux grab ends whenever a device is plugged in, because it opens the
/// device before udev has made it readable, and also when the process is stopped
/// and continued. Neither says anything against the next attempt.
#[derive(Debug, Default)]
struct Restarts {
    worked: bool,
    used: usize,
}

impl Restarts {
    /// How long to pause before the next attempt, or `None` to give up.
    fn after(&mut self, ran_for: Duration) -> Option<Duration> {
        // A refused grab returns within milliseconds, and is final unless an
        // earlier one worked.
        const NOT_REFUSED: Duration = Duration::from_millis(500);
        // Long enough that a grab dying over and over runs out of attempts.
        const STABLE: Duration = Duration::from_secs(10);
        self.worked |= ran_for >= NOT_REFUSED;
        if ran_for >= STABLE {
            self.used = 0;
        }
        if !self.worked {
            return None;
        }
        let delay = RESTART_DELAYS.get(self.used).copied();
        self.used += 1;
        delay
    }
}

/// Where the grab thread is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting, for so long that the user should know, until no key is down.
    KeysHeld,
    /// About to grab.
    Grabbing,
    /// The grab ended and will be started again.
    Restarting,
}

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

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// Should this key be taken from the focused application, as far as the
    /// pack is concerned?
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
    /// grab has neither failed nor proven itself yet, be it the first or one
    /// that replaces a grab that ended.
    NotStarted,
    /// Capture starts as soon as no key is down.
    KeysHeld,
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
    /// Call [`Gate::done`] once per event, after acting on it.
    pub events: Receiver<Captured>,
    pub policy: Arc<Policy>,
    pub gate: Arc<Gate>,
    status: Status,
    /// Why the backend in use failed. Its thread owns the only sender, so a
    /// disconnect means the thread has ended.
    failure: Receiver<String>,
    phases: Receiver<Phase>,
    /// Kept so the observing fallback can be started later.
    tap: Tap,
    /// A field so that tests can fall back without listening to a real desktop.
    start_observer: fn(Tap) -> Receiver<String>,
    /// When the grab in use was started, if it has been.
    started: Option<Instant>,
}

/// What a backend needs to report to the app.
#[derive(Clone)]
pub struct Tap {
    events: Sender<Captured>,
    policy: Arc<Policy>,
    gate: Arc<Gate>,
}

impl Tap {
    fn new() -> (Self, Receiver<Captured>) {
        let (events, received) = unbounded();
        let tap = Tap {
            events,
            policy: Arc::new(Policy::new()),
            gate: Arc::new(Gate::default()),
        };
        (tap, received)
    }

    fn report(&self, event: Captured) {
        self.gate.sent();
        let _ = self.events.send(event);
    }
}

/// Turns what one backend hears into reports.
struct Listener {
    tap: Tap,
    router: Router,
    /// Whether the application never sees the keys a chord takes.
    takes: bool,
    /// Whether the backend also hears the keys anysteno types.
    hears_typing: bool,
    /// How long an event may be held up. Zero for a backend that only hears
    /// of keys the application already has.
    patience: Duration,
    /// Asked at the first key event, and not before, because until then the
    /// grab may not have begun and another modifier could still go down unseen.
    modifiers_down: Option<Box<dyn FnOnce() -> Vec<&'static str>>>,
}

impl Listener {
    #[cfg_attr(not(feature = "suppress"), allow(dead_code))]
    fn grabbing(tap: Tap, keyboards: Option<devices::Keyboards>) -> Self {
        Self {
            tap,
            router: Router::default(),
            takes: true,
            // evdev is below the display server that typed keys go to.
            hears_typing: !cfg!(target_os = "linux"),
            patience: PATIENCE,
            modifiers_down: keyboards.map(|k| Box::new(move || k.modifiers_down()) as _),
        }
    }

    fn observing(tap: Tap) -> Self {
        Self {
            tap,
            router: Router::default(),
            takes: false,
            hears_typing: true,
            patience: Duration::ZERO,
            modifiers_down: None,
        }
    }

    fn hear(&mut self, event: &EventType) -> Verdict {
        let (key, pressed) = match event {
            EventType::KeyPress(key) => (key, true),
            EventType::KeyRelease(key) => (key, false),
            // A click can move the focus away from text still being typed.
            EventType::ButtonPress(_) => {
                self.tap.gate.wait_for_text(self.patience);
                self.passed();
                return Verdict::default();
            }
            _ => return Verdict::default(),
        };
        // Only the press: the key-up of a chord key must be heard even while
        // the chord before it is being typed.
        if pressed && self.hears_typing && self.tap.gate.is_echo() {
            return Verdict::default();
        }
        let name = rdev_key_name(*key);
        for modifier in self.modifiers_down.take().map(|f| f()).unwrap_or_default() {
            // The event at hand speaks for itself.
            if modifier != name {
                self.router.already_down(modifier);
            }
        }
        let chords = self.tap.policy.consumes(&name);
        let verdict = self.router.key(&name, pressed, chords);
        if verdict.app_acts {
            self.tap.gate.wait_for_text(self.patience);
        }
        self.tap.gate.set_modifier(self.router.modifier_held());
        match &verdict.report {
            None => {}
            Some(Captured::Passed) => self.passed(),
            Some(report) => {
                if !self.takes {
                    self.passed();
                }
                self.tap.report(report.clone());
            }
        }
        verdict
    }

    fn passed(&self) {
        // Ordinary typing while no chord can come of it is nobody's business.
        if self.tap.policy.is_active() {
            self.tap.report(Captured::Passed);
        }
    }
}

/// Start capturing. Returns immediately; keep calling [`Capture::poll`] for as
/// long as the capture is in use, because a backend can fail at any time.
pub fn spawn() -> Capture {
    let (tap, events) = Tap::new();
    let (failure_tx, failure) = unbounded::<String>();
    let (phase_tx, phases) = unbounded();
    {
        let tap = tap.clone();
        thread::spawn(move || {
            if let Some(err) = keep_grabbing(&tap, &phase_tx) {
                let _ = failure_tx.send(err);
            }
        });
    }
    Capture::new(tap, events, failure, phases, observe)
}

/// Grab until it is refused or keeps ending. One thread runs every attempt, so
/// that two grabs can never compete for the keyboard. Returns like
/// [`grab_loop`].
fn keep_grabbing(tap: &Tap, phases: &Sender<Phase>) -> Option<String> {
    let mut restarts = Restarts::default();
    loop {
        let keyboards = devices::wait_until_released(|| {
            let _ = phases.send(Phase::KeysHeld);
        });
        let _ = phases.send(Phase::Grabbing);
        let started = Instant::now();
        let ended = grab_loop(tap.clone(), keyboards);
        // Whatever is down now comes up unheard.
        tap.gate.set_modifier(false);
        tap.report(Captured::Voided);
        let Some(delay) = restarts.after(started.elapsed()) else {
            // The reason alone would read as if this had never worked.
            return ended.map(|reason| match restarts.used {
                0 => reason,
                _ => format!("it stopped and could not be started again: {reason}"),
            });
        };
        let _ = phases.send(Phase::Restarting);
        devices::wait_until_settled(delay);
    }
}

impl Capture {
    fn new(
        tap: Tap,
        events: Receiver<Captured>,
        failure: Receiver<String>,
        phases: Receiver<Phase>,
        start_observer: fn(Tap) -> Receiver<String>,
    ) -> Self {
        Capture {
            events,
            policy: Arc::clone(&tap.policy),
            gate: Arc::clone(&tap.gate),
            status: Status::NotStarted,
            failure,
            phases,
            tap,
            start_observer,
            started: None,
        }
    }

    /// Keep the status true to what the backend is doing. Cheap; intended to
    /// be called on every capture poll.
    pub fn poll(&mut self) {
        while let Ok(phase) = self.phases.try_recv() {
            // The grab thread's last words can arrive after its failure.
            if matches!(self.status, Status::Observing(_) | Status::Unavailable(_)) {
                break;
            }
            self.started = (phase == Phase::Grabbing).then(Instant::now);
            self.status = match phase {
                Phase::KeysHeld => Status::KeysHeld,
                Phase::Grabbing | Phase::Restarting => Status::NotStarted,
            };
        }
        let reason = match self.failure.try_recv() {
            Ok(reason) => reason,
            // rdev can return `Ok(())` when its event loop ends, which is no
            // error to rdev but leaves nothing capturing here.
            Err(TryRecvError::Disconnected) => {
                "the capture thread ended without giving a reason".to_string()
            }
            Err(TryRecvError::Empty) => {
                let proven = self.started.is_some_and(|at| at.elapsed() >= GRAB_GRACE);
                if self.status == Status::NotStarted && proven {
                    self.status = Status::Suppressing;
                }
                return;
            }
        };
        match &self.status {
            // `Suppressing` only means that grab has not failed so far.
            Status::NotStarted | Status::KeysHeld | Status::Suppressing => {
                self.failure = (self.start_observer)(self.tap.clone());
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
    pub fn fake(start_observer: fn(Tap) -> Receiver<String>) -> (Self, Sender<String>) {
        let (tap, events) = Tap::new();
        let (grab, failure) = unbounded();
        let mut capture = Capture::new(tap, events, failure, unbounded().1, start_observer);
        capture.started = Some(Instant::now() - GRAB_GRACE);
        (capture, grab)
    }

    /// The user's hands on the keyboard of a [`fake`](Capture::fake) capture
    /// that grabs.
    #[cfg(test)]
    pub fn hands(&self) -> impl FnMut(EventType) -> bool {
        let mut listener = Listener::grabbing(self.tap.clone(), None);
        // The test plays both sides on one thread, so waiting would only time
        // out.
        listener.patience = Duration::ZERO;
        move |event| listener.hear(&event).take
    }
}

/// Start the observe-only backend, used when grab failed. Returns where its own
/// failure will be reported.
fn observe(tap: Tap) -> Receiver<String> {
    let (failure_tx, failure_rx) = unbounded();
    thread::spawn(move || {
        let mut listener = Listener::observing(tap);
        let callback = move |event: rdev::Event| {
            listener.hear(&event.event_type);
        };
        if let Err(err) = rdev::listen(callback) {
            let _ = failure_tx.send(describe_listen_error(&format!("{err:?}")));
        }
    });
    failure_rx
}

/// Run `rdev::grab`, which blocks for as long as it is capturing. Returns
/// `Some(reason)` if it failed, `None` if it ended without an error.
fn grab_loop(tap: Tap, keyboards: devices::Keyboards) -> Option<String> {
    #[cfg(feature = "suppress")]
    {
        // rdev asks for `Fn` on Linux.
        let listener = std::cell::RefCell::new(Listener::grabbing(tap, Some(keyboards)));
        let callback = move |event: rdev::Event| -> Option<rdev::Event> {
            let verdict = listener.borrow_mut().hear(&event.event_type);
            if cfg!(target_os = "linux") && verdict.stuck {
                // The X server also takes a key-up from its own test keyboard,
                // where this goes. A Wayland compositor has no such way in.
                let _ = rdev::simulate(&event.event_type);
            }
            (!verdict.take).then_some(event)
        };
        match rdev::grab(callback) {
            Ok(()) => None,
            Err(err) => Some(describe_grab_error(std::env::consts::OS, &format!("{err:?}"))),
        }
    }
    #[cfg(not(feature = "suppress"))]
    {
        let _ = (tap, keyboards);
        Some("this build has the `suppress` feature turned off".to_string())
    }
}

/// Turn rdev's error into something a user can act on.
#[cfg(feature = "suppress")]
fn describe_grab_error(os: &str, raw: &str) -> String {
    if os == "linux" {
        if raw.contains("PermissionDenied") || raw.contains("code: 13") {
            return "no permission to read /dev/input — add your user to the `input` group \
                    and log back in"
                .to_string();
        }
        if raw.contains("NotFound") || raw.contains("code: 2") {
            return "no /dev/input devices are visible to this process".to_string();
        }
    }
    // Only a refused event tap is an Accessibility problem. For any other error
    // this would send the user to a permission they have already granted.
    if os == "macos" && raw == "EventTapError" {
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

    fn healthy_observer(_: Tap) -> Receiver<String> {
        let (report, failure) = unbounded();
        // Dropping the sender would say that the observer has ended.
        std::mem::forget(report);
        failure
    }

    fn refused_observer(_: Tap) -> Receiver<String> {
        let (report, failure) = unbounded();
        report.send("no X11 display".to_string()).unwrap();
        failure
    }

    fn silently_ended_observer(_: Tap) -> Receiver<String> {
        unbounded().1
    }

    fn polled(capture: &mut Capture) -> Status {
        capture.poll();
        capture.status()
    }

    #[test]
    fn suppression_is_not_claimed_until_grab_had_time_to_refuse() {
        let (mut capture, _grab) = Capture::fake(healthy_observer);
        capture.started = Some(Instant::now());
        assert_eq!(polled(&mut capture), Status::NotStarted);
    }

    #[test]
    fn a_grab_that_does_not_refuse_is_reported_as_suppressing() {
        let (mut capture, _grab) = Capture::fake(healthy_observer);
        assert_eq!(polled(&mut capture), Status::Suppressing);
        assert_eq!(polled(&mut capture), Status::Suppressing);
    }

    #[test]
    fn a_restarting_grab_does_not_claim_to_suppress_until_it_has_proven_itself() {
        let (mut capture, _grab) = Capture::fake(healthy_observer);
        let (phase, phases) = unbounded();
        capture.phases = phases;
        assert_eq!(polled(&mut capture), Status::Suppressing);
        phase.send(Phase::Restarting).unwrap();
        assert_eq!(polled(&mut capture), Status::NotStarted);
        assert_eq!(polled(&mut capture), Status::NotStarted, "no grab, no proof");
        phase.send(Phase::KeysHeld).unwrap();
        assert_eq!(polled(&mut capture), Status::KeysHeld);
        phase.send(Phase::Grabbing).unwrap();
        assert_eq!(polled(&mut capture), Status::NotStarted);
        capture.started = Some(Instant::now() - GRAB_GRACE);
        assert_eq!(polled(&mut capture), Status::Suppressing);
    }

    #[test]
    fn a_failure_is_not_taken_back_by_a_phase_that_arrives_late() {
        let (mut capture, grab) = Capture::fake(healthy_observer);
        let (phase, phases) = unbounded();
        capture.phases = phases;
        grab.send(DENIED.to_string()).unwrap();
        assert_eq!(polled(&mut capture), Status::Observing(DENIED.to_string()));
        phase.send(Phase::Grabbing).unwrap();
        assert_eq!(polled(&mut capture), Status::Observing(DENIED.to_string()));
    }

    #[test]
    fn a_refused_grab_is_not_tried_again() {
        assert_eq!(Restarts::default().after(Duration::from_millis(20)), None);
    }

    #[test]
    fn a_grab_that_worked_is_started_again_a_bounded_number_of_times() {
        let mut restarts = Restarts::default();
        let ran = [Duration::from_secs(3), Duration::from_millis(20)];
        let delays: Vec<_> = std::iter::once(ran[0])
            .chain(std::iter::repeat(ran[1]))
            .map_while(|ran_for| restarts.after(ran_for))
            .collect();
        assert_eq!(delays, RESTART_DELAYS);
    }

    #[test]
    fn a_grab_that_worked_for_long_gets_every_attempt_back() {
        let mut restarts = Restarts::default();
        for _ in 0..50 {
            let delay = restarts.after(Duration::from_secs(60));
            assert_eq!(delay, Some(RESTART_DELAYS[0]));
        }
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

    /// Asked only once: from then on the capture hears every modifier itself.
    #[test]
    fn a_modifier_down_when_the_capture_begins_makes_a_shortcut() {
        let mut listener = Listener::grabbing(Tap::new().0, None);
        listener.tap.policy.set_keys(["KeyC".to_string()].into());
        listener.tap.policy.set_active(true);
        listener.modifiers_down = Some(Box::new(|| vec!["ControlLeft"]));
        let (c, ctrl) = (rdev::Key::KeyC, rdev::Key::ControlLeft);
        assert!(!listener.hear(&EventType::KeyPress(c)).take);
        assert!(listener.tap.gate.type_key(|| ()).is_none());
        listener.hear(&EventType::KeyRelease(c));
        assert!(listener.hear(&EventType::KeyRelease(ctrl)).stuck);
        listener.hears_typing = false;
        assert!(listener.hear(&EventType::KeyPress(c)).take);
    }

    /// While observing, the application gets the letters of every chord too, so
    /// anysteno's text is never the last thing in front of the cursor.
    #[test]
    fn a_chord_counts_as_input_to_the_application_only_while_observing() {
        for observing in [true, false] {
            let (tap, events) = Tap::new();
            tap.policy.set_keys(["KeyC".to_string()].into());
            tap.policy.set_active(true);
            let mut listener = match observing {
                true => Listener::observing(tap),
                false => Listener::grabbing(tap, None),
            };
            listener.hear(&EventType::KeyPress(rdev::Key::KeyC));
            assert_eq!(events.try_iter().any(|e| e == Captured::Passed), observing);
        }
    }

    #[cfg(feature = "suppress")]
    #[test]
    fn only_a_refused_event_tap_is_blamed_on_accessibility() {
        let describe = |error| describe_grab_error("macos", &format!("{error:?}"));
        assert!(describe(rdev::GrabError::EventTapError).contains("Accessibility"));
        assert_eq!(describe(rdev::GrabError::LoopSourceError), "LoopSourceError");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_missing_x_display_is_named_rather_than_shown_as_an_rdev_error() {
        let raw = format!("{:?}", rdev::ListenError::KeyboardError);
        assert!(describe_listen_error(&raw).contains("X11 display"));
    }
}
