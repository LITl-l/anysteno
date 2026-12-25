//! The application model: input routing, output routing, and every action the
//! screens can take. It knows nothing about the UI toolkit.
//!
//! Two input paths feed the same `steno_core::Engine`:
//!   * **In-app** reads the window's own key events (window focused).
//!   * **System-wide** reads the global capture channel and injects text.
//!
//! Everything the engine produces is normalised into [`StenoEvent`]s, which the
//! active screen consumes. Screens therefore never touch the engine, the
//! capture thread or the injector — they see a list of things that happened.
//!
//! The UI keeps one `Model` on its engine thread and re-reads it after every
//! change (`ui::Store`); key events and a capture poll timer are the only
//! things that drive it besides button presses.

use std::sync::Arc;

use steno_core::{
    Curriculum, Engine, Entry, Formatter, KeyEvent, Output, Pack, ReverseIndex, Translation,
    Undo,
};

use crate::platform::capture;
use crate::platform::inject::{Injector, Partial};
use crate::platform::keymap::{is_layout_name, is_space, nsh_key_name};
use crate::platform::route::Captured;
use crate::state::{load_packs, LoadedPacks, LoadedSettings, Mode, Paths, Screen, Settings};
use crate::ui::learn::LearnState;
use crate::ui::lookup::LookupState;
use crate::ui::onboarding::WalkthroughState;
use crate::ui::practice::PracticeState;
use crate::ui::theme::{Theme, ThemeMode};
use crate::ui::{learn, onboarding, practice};

/// Something the engine produced, in the order it happened.
#[derive(Debug, Clone)]
pub enum StenoEvent {
    /// A chord was completed and rendered to this stroke.
    Stroke(String),
    /// A stroke (or run of strokes) translated to this dictionary string,
    /// before Plover formatting (e.g. `{&c}`). Screens render it with
    /// `steno_core::display` or a `Formatter`.
    Text(String),
    /// A stroke with no dictionary entry.
    NoMatch(String),
    /// The pack's undo chord, and what it removes.
    Undo(Undo),
}

/// How a translation reads on screen: its Plover formatting applied (`c` for
/// `{&c}`), or the raw string for one that renders nothing on its own, such as
/// `{-|}`, so the user still sees what the chord did.
pub fn shown(translation: &str) -> String {
    let text = steno_core::display(translation);
    if text.is_empty() {
        translation.to_string()
    } else {
        text
    }
}

/// Everything read from disk before the window opens, so the saved window size
/// can be applied to the window rather than resizing visibly after it shows.
pub struct Boot {
    pub paths: Paths,
    pub settings: LoadedSettings,
    pub packs: LoadedPacks,
}

/// Load config and packs.
pub fn boot(paths: Paths) -> Boot {
    let unwritten = paths.seed_default_packs();
    let settings = paths.load_settings();
    let mut packs = load_packs(&paths.packs_dir);
    packs.warnings.extend(unwritten);
    Boot {
        paths,
        settings,
        packs,
    }
}

pub struct Model {
    pub paths: Paths,
    pub settings: Settings,
    engine: Engine,
    pub packs: Vec<Pack>,
    /// Pack-loading problems, surfaced in Settings rather than discarded.
    pub warnings: Vec<String>,
    /// Codes in `packs` that are the embedded copy because the one on disk
    /// did not load.
    stand_ins: Vec<String>,
    /// What was wrong with `settings.json` at the start of this session.
    settings_problem: Option<String>,
    /// Why the latest save failed; `None` once one works again.
    save_problem: Option<String>,
    /// See [`LoadedSettings::can_save`].
    can_save: bool,

    /// Derived from the active pack; rebuilt when the pack changes.
    pub curriculum: Curriculum,
    pub index: ReverseIndex,

    capture: Option<capture::Capture>,
    /// The error says why nothing can be typed.
    injector: Result<Injector, String>,
    /// Practice was not the place that keys went to when `tick` last looked.
    away: bool,

    /// The start of the Practice page, which undo does not reach any more: see
    /// [`Model::cut_undo`].
    written: String,
    /// Renders the rest of the page with the pack's Plover formatting, and
    /// remembers each step so undo removes exactly that.
    formatter: Formatter,

    pub walkthrough: WalkthroughState,
    pub learn: LearnState,
    pub practice: PracticeState,
    pub lookup: LookupState,

    pub font_status: String,
    pub status: String,
    /// Why typing into the other application is in trouble. Apart from
    /// `status`, which also carries file problems, so that neither hides the
    /// other. Empty on every other screen.
    pub typing_status: String,
    /// A text field has the keyboard: chording into a search box would make
    /// it unusable, so the engine leaves keys alone meanwhile.
    pub typing: bool,
    /// Latest window size, and the one last written to settings.
    window_size: Option<[f32; 2]>,
    saved_window: Option<[f32; 2]>,
    /// Something changed that must reach disk.
    dirty: bool,
}

impl Model {
    pub fn new(boot: Boot) -> Self {
        let Boot {
            paths,
            settings:
                LoadedSettings {
                    settings,
                    problem: settings_problem,
                    can_save,
                },
            packs:
                LoadedPacks {
                    packs,
                    mut warnings,
                    stand_ins,
                },
        } = boot;

        let active = packs
            .iter()
            .find(|p| p.code == settings.pack_code)
            .or_else(|| packs.first())
            .cloned()
            .expect("at least one pack is always present");
        // The saved choice stays as it is: the pack may only need a repair.
        let fallback = (active.code != settings.pack_code)
            .then(|| fallback_note(&settings.pack_code, &active.name));
        warnings.splice(0..0, fallback.clone());
        let status = settings_problem.clone().or(fallback).unwrap_or_default();
        let (index, curriculum) = teach(&active);
        let formatter = new_formatter(&active, settings.mode);
        let mut engine = Engine::new(active);
        engine.set_enabled(settings.enabled);
        let saved_window = settings.window;

        Self {
            paths,
            settings,
            engine,
            packs,
            warnings,
            stand_ins,
            settings_problem,
            save_problem: None,
            can_save,
            curriculum,
            index,
            capture: None,
            injector: Err("typing has not been set up yet".to_string()),
            away: true,
            written: String::new(),
            formatter,
            walkthrough: WalkthroughState::default(),
            learn: LearnState::default(),
            practice: PracticeState::default(),
            lookup: LookupState::default(),
            font_status: crate::fonts::status(),
            status,
            typing_status: String::new(),
            typing: false,
            window_size: None,
            saved_window,
            dirty: false,
        }
    }

    /// Stands in for the capture that system-wide mode would start, which takes
    /// the real keyboard.
    #[cfg(test)]
    pub fn with_capture(mut self, capture: capture::Capture) -> Self {
        self.capture = Some(capture);
        self
    }

    /// Stands in for the injector, which would type into whatever has the
    /// focus.
    #[cfg(test)]
    pub fn with_injector(mut self, injector: Injector) -> Self {
        self.injector = Ok(injector);
        self
    }

    // --- reads ----------------------------------------------------------

    pub fn pack(&self) -> &Pack {
        self.engine.pack()
    }

    pub fn theme(&self) -> Theme {
        Theme::new(self.settings.theme)
    }

    /// Steno ids of the keys held right now.
    pub fn held(&self) -> Vec<String> {
        self.engine.held_steno_ids()
    }

    /// Strokes the translator is still deciding about.
    pub fn pending(&self) -> Vec<String> {
        self.engine.pending().to_vec()
    }

    /// Everything written on the Practice screen.
    pub fn output(&self) -> String {
        self.written.clone() + self.formatter.text()
    }

    pub fn onboarding(&self) -> bool {
        !self.settings.onboarded
    }

    /// Whether key events drive the engine rather than the widgets.
    pub fn wants_keys(&self) -> bool {
        !self.typing && (self.onboarding() || self.settings.screen.captures_keys())
    }

    /// Whether input comes from the global capture rather than the window.
    pub fn system_wide(&self) -> bool {
        !self.onboarding()
            && self.settings.screen == Screen::Practice
            && self.settings.mode == Mode::SystemWide
    }

    /// What to tell the user about key suppression.
    pub fn suppression_status(&self) -> capture::Status {
        match &self.capture {
            None => capture::Status::NotStarted,
            Some(c) => c.status(),
        }
    }

    /// Everything wrong with the files on disk, for Settings to list.
    pub fn problems(&self) -> Vec<String> {
        self.settings_problem
            .iter()
            .chain(&self.save_problem)
            .chain(&self.warnings)
            .cloned()
            .collect()
    }

    // --- persistence ----------------------------------------------------

    /// Write settings if anything asked for it. Called after every change.
    pub fn persist_if_dirty(&mut self) {
        if self.dirty {
            self.persist();
        }
    }

    /// Save, and return whether the user has something new to read about it:
    /// the first of several failures in a row, or the end of them.
    fn persist(&mut self) -> bool {
        // Also after a failure: the timer retries, while `persist_if_dirty`
        // would do so on every capture poll.
        self.dirty = false;
        if !self.can_save {
            return false;
        }
        if self.window_size.is_some() {
            self.settings.window = self.window_size;
        }
        let problem = match self.paths.save_settings(&self.settings) {
            Ok(()) => {
                self.saved_window = self.settings.window;
                None
            }
            Err(e) => Some(format!(
                "Settings and lesson progress cannot be saved to {}: {e}. anysteno keeps trying; \
                 what is not saved is lost when you close it.",
                self.paths.settings_file.display()
            )),
        };
        if problem == self.save_problem {
            return false;
        }
        self.status = problem
            .clone()
            .unwrap_or_else(|| "saving works again".to_string());
        self.save_problem = problem;
        true
    }

    /// Record the window's size; it reaches disk with the next save rather
    /// than on every resize step.
    pub fn set_window_size(&mut self, size: [f32; 2]) {
        self.window_size = Some(size);
    }

    /// Periodic save of the window size, run on a timer because the size is
    /// saved every few seconds rather than on exit: only writes when the size
    /// actually moved, or to retry a save that failed. Returns whether anything
    /// changed that the screen shows.
    pub fn save_window_if_changed(&mut self) -> bool {
        let moved = self.window_size.is_some() && self.window_size != self.saved_window;
        (moved || self.save_problem.is_some()) && self.persist()
    }

    // --- packs ----------------------------------------------------------

    /// Switch to a pack because the user chose it.
    pub fn set_pack(&mut self, index: usize) {
        let Some(pack) = self.packs.get(index).cloned() else {
            return;
        };
        self.settings.pack_code = pack.code.clone();
        self.dirty = true;
        self.open_pack(pack);
    }

    /// Switch to a pack without touching the saved choice.
    fn open_pack(&mut self, pack: Pack) {
        (self.index, self.curriculum) = teach(&pack);
        self.engine.set_pack(pack);
        // A drill from the previous language would be nonsense here.
        self.learn = LearnState::default();
        self.practice.clear();
        self.written.clear();
        // Its strokes belong to the old pack, and mean something else (or
        // nothing) on the new pack's keyboard.
        self.lookup.selected = None;
        self.formatter = new_formatter(self.engine.pack(), self.settings.mode);
    }

    pub fn reload_packs(&mut self) {
        let loaded = load_packs(&self.paths.packs_dir);
        let was_stand_in = self.stand_ins.contains(&self.pack().code);
        self.packs = loaded.packs;
        self.warnings = loaded.warnings;
        self.stand_ins = loaded.stand_ins;
        self.status = format!("reloaded {} pack(s)", self.packs.len());

        let find = |code: &str| self.packs.iter().position(|p| p.code == code);
        let open = self.pack().clone();
        let chosen = &self.settings.pack_code;
        // The embedded copy is no replacement for a pack that did load before:
        // it lacks whatever the user changed.
        let broke = |code: &str| {
            code == open.code
                && !was_stand_in
                && self.stand_ins.iter().any(|stand_in| stand_in == code)
        };
        let note = match find(chosen).or_else(|| find(&open.code)) {
            Some(i) if !broke(&self.packs[i].code) => {
                let pack = self.packs[i].clone();
                let note = (pack.code != *chosen).then(|| fallback_note(chosen, &pack.name));
                self.open_pack(pack);
                note
            }
            _ => {
                let note = format!(
                    "“{}” could not be loaded again, so the version from before stays open. Fix \
                     the problem listed in Settings, then press Reload packs.",
                    open.name
                );
                self.stand_ins.retain(|code| *code != open.code);
                self.packs.retain(|p| p.code != open.code);
                self.packs.push(open);
                self.packs.sort_by(|a, b| a.code.cmp(&b.code));
                Some(note)
            }
        };
        if let Some(note) = note {
            self.status = note.clone();
            self.warnings.insert(0, note);
        }
    }

    // --- screen and settings actions -------------------------------------

    pub fn navigate(&mut self, screen: Screen) {
        // A text field on the screen being left goes with it, and may not
        // report losing the focus as it unmounts.
        self.typing = false;
        if self.settings.screen != screen {
            self.end_strokes();
            self.learn.abandon_word();
            self.settings.screen = screen;
            self.dirty = true;
        }
    }

    /// End what is being chorded, because the keys or the text are about to go
    /// somewhere else.
    fn end_strokes(&mut self) {
        // A stroke still waiting for a longer entry was finished on this page,
        // so its text stays here. In system-wide mode it is dropped instead:
        // coming here took the focus from the document it was meant for, and
        // typing it now would send it to anysteno itself.
        if self.settings.screen == Screen::Practice && !self.system_wide() {
            let mut events = Vec::new();
            self.settle(&mut events);
            self.dispatch(&events);
        }
        // Whatever takes the keys next, if anything does, never hears of the
        // release that would end this chord.
        self.engine.reset();
    }

    pub fn finish_onboarding(&mut self) {
        self.engine.reset();
        self.settings.onboarded = true;
        self.settings.screen = Screen::Learn;
        self.dirty = true;
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if self.settings.mode != mode {
            self.end_strokes();
            self.settings.mode = mode;
            self.cut_undo();
            self.dirty = true;
        }
    }

    pub fn set_theme(&mut self, theme: ThemeMode) {
        if self.settings.theme != theme {
            self.settings.theme = theme;
            self.dirty = true;
        }
    }

    pub fn set_show_hints(&mut self, on: bool) {
        self.settings.show_hints = on;
        self.dirty = true;
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.settings.enabled = on;
        self.engine.set_enabled(on);
        self.dirty = true;
    }

    pub fn reset_progress(&mut self) {
        let code = self.pack().code.clone();
        self.settings.progress.remove(&code);
        self.learn = LearnState::default();
        self.dirty = true;
    }

    // --- learn actions ---------------------------------------------------

    pub fn start_lesson(&mut self, index: usize) {
        // Keys pressed on the lesson list are no answer to the first word.
        self.engine.reset();
        self.learn.start(&self.curriculum, index);
    }

    pub fn end_lesson(&mut self) {
        self.learn.stop();
    }

    pub fn skip_word(&mut self) {
        let code = self.pack().code.clone();
        if self.learn.skip(&code, &mut self.settings) {
            self.dirty = true;
        }
    }

    // --- practice actions -----------------------------------------------

    pub fn clear_output(&mut self) {
        self.written.clear();
        self.formatter = new_formatter(self.engine.pack(), self.settings.mode);
        self.practice.clear();
    }

    // --- lookup actions -------------------------------------------------

    pub fn set_query(&mut self, query: &str) {
        if self.lookup.query != query {
            self.lookup.query = query.to_string();
            self.lookup.selected = None;
        }
    }

    pub fn select_entry(&mut self, entry: Entry) {
        self.lookup.selected = Some(entry);
    }

    // --- output routing -------------------------------------------------

    /// Render one translation onto the Practice page and, in system-wide
    /// mode, make the focused application match.
    fn emit(&mut self, translation: &str) {
        let before = self.formatter.text().to_string();
        let edit = self.formatter.apply(translation);
        let Err(partial) = self.type_edit(&edit) else {
            return;
        };
        if partial.sent == 0 {
            // As if it had not been chorded, and undo still reaches what was
            // typed before.
            self.formatter.undo();
        } else {
            self.cut_undo_at(&partial.result(&before, &edit));
        }
        self.typing_status = partial.reason;
    }

    /// The Undo button: the same step as the undo chord.
    pub fn undo(&mut self) {
        if self.engine.undo() == Undo::Written {
            self.undo_written();
        }
    }

    fn undo_written(&mut self) {
        let before = self.formatter.text().to_string();
        let edit = self.formatter.undo();
        if let Err(partial) = self.type_edit(&edit) {
            self.cut_undo_at(&partial.result(&before, &edit));
            self.typing_status = partial.reason;
        }
    }

    /// Send a formatter edit to the focused application: backspaces first,
    /// then text. A retro operator such as `{*-|}` can rewrite a word that
    /// is already there, which arrives here as backspaces plus the new word.
    fn type_edit(&mut self, edit: &Output) -> Result<(), Partial> {
        if self.settings.mode != Mode::SystemWide {
            return Ok(());
        }
        match &mut self.injector {
            Ok(injector) => injector.send(edit),
            Err(reason) => Err(Partial {
                sent: 0,
                reason: reason.clone(),
            }),
        }
    }

    /// Put the page so far out of reach of undo and of the operators that
    /// rewrite the previous word.
    ///
    /// Both work by sending backspaces, which delete whatever is in front of
    /// the cursor. As soon as anything but anysteno may have moved the cursor,
    /// changed the text or switched the window, that can be the user's own.
    fn cut_undo(&mut self) {
        let text = self.formatter.text().to_string();
        self.cut_undo_at(&text);
    }

    /// [`cut_undo`](Model::cut_undo), where `text` is what the application
    /// really has of what the formatter wrote.
    fn cut_undo_at(&mut self, text: &str) {
        self.written.push_str(text);
        let mut fresh = new_formatter(self.engine.pack(), self.settings.mode);
        if !self.written.is_empty() {
            fresh = fresh.continuing();
        }
        // A full stop, Return and the next sentence belong together.
        let mut old = std::mem::replace(&mut self.formatter, fresh);
        old.apply("xx");
        if old.text().ends_with("Xx") {
            self.formatter.apply("{-|}");
        }
    }

    // --- input ----------------------------------------------------------

    /// Tell the capture thread which keys to take, if any.
    ///
    /// Called on every capture poll so the policy can never be left stale:
    /// switching pack, disabling translation or leaving system-wide mode all
    /// release the keyboard on the very next poll.
    fn sync_suppression(&self, wanted: bool) {
        let Some(capture) = &self.capture else {
            return;
        };
        let active = wanted && self.settings.enabled;
        if active {
            let layout = &self.engine.pack().layout;
            let keys = layout
                .order()
                .iter()
                .flat_map(|k| layout.physical_keys_for(&k.id))
                .map(str::to_string)
                .collect();
            capture.policy.set_keys(keys);
        }
        capture.policy.set_active(active);
    }

    /// A key went down or up in anysteno's own window. `code` and `key` are
    /// the event's physical and printed key. Returns whether anything changed
    /// that the screen shows.
    pub fn key(&mut self, code: &str, key: &str, down: bool, repeat: bool) -> bool {
        // Escape leaves whatever is in progress. It is never a steno key, so it
        // is safe to bind while chording.
        if down && key == "Escape" && self.learn.is_drilling() {
            self.learn = LearnState::default();
            return true;
        }
        if self.system_wide() || !self.wants_keys() {
            return false;
        }

        let mut events = Vec::new();
        if is_space(code, key) {
            if down {
                self.settle(&mut events);
                if self.settings.screen == Screen::Learn {
                    self.learn.settle(self.engine.pack());
                }
            }
        } else {
            if repeat {
                return false;
            }
            let Some(name) = nsh_key_name(code, key) else {
                return false;
            };
            let out = self.engine.on_key(&if down {
                KeyEvent::down(name)
            } else {
                KeyEvent::up(name)
            });
            collect(out, &mut events);
            // The walkthrough promises the word as the last key comes up, and
            // has not said that Space settles a stroke that could go on.
            if self.onboarding() {
                self.settle(&mut events);
            }
        }
        self.dispatch(&events);
        // Holding a key changes the keyboard highlight even with no event.
        true
    }

    /// Resolve strokes still waiting for a longer entry.
    fn settle(&mut self, events: &mut Vec<StenoEvent>) {
        for t in self.engine.flush() {
            push_translation(t, events);
        }
    }

    /// The capture poll: runs every few milliseconds. Returns whether anything
    /// changed that the screen shows.
    pub fn tick(&mut self) -> bool {
        if !self.system_wide() {
            self.away = true;
            let changed = !std::mem::take(&mut self.typing_status).is_empty();
            // Not capturing globally: stop consuming keys immediately, then
            // drain anything the thread queued so the channel can't grow
            // without bound.
            self.sync_suppression(false);
            if let Some(c) = &self.capture {
                while c.events.try_recv().is_ok() {
                    c.gate.done();
                }
            }
            return changed;
        }

        let mut changed = false;
        if self.capture.is_none() {
            let capture = capture::spawn();
            let injector = Injector::new(Arc::clone(&capture.gate));
            self.capture = Some(capture);
            self.injector = injector.map_err(|e| e.to_string());
            if let Err(reason) = &self.injector {
                self.typing_status = reason.clone();
            }
            changed = true;
        }
        if std::mem::take(&mut self.away) {
            self.cut_undo();
        }
        // A backend can fail at any time, so its status is read on every poll
        // rather than settled once at start-up.
        let before = self.suppression_status();
        if let Some(c) = self.capture.as_mut() {
            c.poll();
            // Only news: repeated on every poll it would hide any other
            // message, such as why a word could not be typed.
            let message = match c.status() {
                same if same == before => None,
                capture::Status::NotStarted
                | capture::Status::KeysHeld
                | capture::Status::Suppressing => None,
                capture::Status::Observing(reason) => {
                    Some(format!("keys are not suppressed: {reason}"))
                }
                // In-app chording still works, so this names the global capture.
                capture::Status::Unavailable(reason) => {
                    Some(format!("global capture is not running: {reason}"))
                }
            };
            if let Some(message) = message {
                self.typing_status = message;
            }
        }
        changed |= self.suppression_status() != before;
        // Suppression follows the engine: the moment translation is off, or
        // the user leaves this mode, every key goes back to the OS.
        self.sync_suppression(true);

        // Only what is waiting now: keys that arrive while this types wait for
        // the next poll, or a fast writer would keep the window from drawing.
        let waiting = self.capture.as_ref().map_or(0, |c| c.events.len());
        for _ in 0..waiting {
            let Some(event) = self.capture.as_ref().and_then(|c| c.events.try_recv().ok()) else {
                break;
            };
            self.captured(event);
            // Only now, with its text typed: a key press the user made after
            // this one may be waiting for it.
            if let Some(c) = &self.capture {
                c.gate.done();
            }
            changed = true;
        }
        changed
    }

    /// Act on one event of the global capture.
    fn captured(&mut self, event: Captured) {
        let key = match event {
            Captured::Down(key) => KeyEvent::down(key),
            Captured::Up(key) => KeyEvent::up(key),
            Captured::Voided => {
                self.engine.abandon_chord();
                return self.cut_undo();
            }
            Captured::Passed => return self.cut_undo(),
        };
        let mut events = Vec::new();
        collect(self.engine.on_key(&key), &mut events);
        self.dispatch(&events);
    }

    /// Feed the active screen.
    fn dispatch(&mut self, events: &[StenoEvent]) {
        if events.is_empty() {
            return;
        }
        if self.onboarding() {
            onboarding::handle_events(&mut self.walkthrough, events);
            return;
        }
        match self.settings.screen {
            Screen::Learn => {
                // The drill judges the strokes itself. Left here, they would
                // join the first word written on the Practice page.
                self.engine.flush();
                let pack = self.engine.pack();
                if learn::handle_events(&mut self.learn, events, pack, &self.index, &mut self.settings) {
                    self.dirty = true;
                }
            }
            Screen::Practice => {
                for event in events {
                    match event {
                        StenoEvent::Text(text) => self.emit(text),
                        StenoEvent::Undo(Undo::Written) => self.undo_written(),
                        _ => {}
                    }
                }
                practice::handle_events(&mut self.practice, events);
            }
            Screen::Dictionary | Screen::Settings => {}
        }
    }
}

/// What to say while another pack stands in for the chosen one.
fn fallback_note(chosen: &str, open: &str) -> String {
    format!(
        "The language you chose, “{chosen}”, could not be loaded, so “{open}” is open instead. \
         Your choice is kept: repair the pack and press Reload packs in Settings, or choose \
         another language there."
    )
}

/// What Learn and Dictionary need to know about a pack, built once per switch:
/// a full Plover dictionary takes long enough to be felt.
///
/// Drills read this window's keys, so a name in `[map]` that the window never
/// reports (a slip, most likely) counts as no key at all.
fn teach(pack: &Pack) -> (ReverseIndex, Curriculum) {
    let layout = pack.layout.restricted_to(is_layout_name);
    let index = ReverseIndex::build(&pack.dict, &layout, &pack.undo_stroke);
    let curriculum = Curriculum::from_index(&index, &layout, &pack.undo_stroke);
    (index, curriculum)
}

/// Turn one engine output into events.
fn collect(out: steno_core::EngineOutput, events: &mut Vec<StenoEvent>) {
    if let Some(stroke) = out.stroke {
        events.push(StenoEvent::Stroke(stroke));
    }
    if let Some(undo) = out.undo {
        events.push(StenoEvent::Undo(undo));
    }
    for t in out.translations {
        push_translation(t, events);
    }
}

fn push_translation(t: Translation, events: &mut Vec<StenoEvent>) {
    match t {
        Translation::Text { text, .. } => events.push(StenoEvent::Text(text)),
        Translation::NoMatch { stroke } => events.push(StenoEvent::NoMatch(stroke)),
    }
}

/// A formatter for the Practice page.
///
/// Spacing follows the pack (`spaces = false` for Japanese). In system-wide
/// mode the first word also leads with a space, following the usual steno
/// space-before convention: the cursor could be anywhere in someone else's
/// document, so "is this the first word?" is a question this app cannot answer,
/// and answering it from anysteno's own page runs the first injected word into
/// whatever text was already there.
fn new_formatter(pack: &Pack, mode: Mode) -> Formatter {
    let formatter = Formatter::with_spaces(pack.spaces);
    match mode {
        Mode::SystemWide => formatter.continuing(),
        Mode::InApp => formatter,
    }
}
