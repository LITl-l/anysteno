//! The Practice screen: free chording with a live stroke feed.
//!
//! Unlike Learn there is no target — this is where you write whatever you like
//! and watch what the engine makes of it. It is also the only screen that can
//! type into other applications, because injecting a drill's answers into
//! whatever window happens to be behind anysteno would be a nasty surprise.

use std::time::Instant;

use nsh_core::prelude::*;
use steno_core::SessionStats;

use super::theme::{font, Theme, SPACE_LG, SPACE_MD, SPACE_SM};
use super::{
    button, card, heading, keyboard, mono, muted, row, selectable, small, space, stat, Store,
};
use crate::app::StenoEvent;
use crate::platform::capture::Status;
use crate::state::Mode;

/// How many recent strokes the feed keeps.
const FEED_LEN: usize = 12;

/// Height of the text area while there is little text in it.
const PAGE_REST: f32 = 66.0;
/// The least the page's card shrinks to: one line of text and its padding.
const PAGE_MIN: f32 = 54.0;
/// The page gives up its height long before the feed does. The feed gives way
/// only when a long suppression note at the smallest window size leaves no
/// other room, and then loses its oldest strokes, which are at the bottom.
const SHRINKS_FIRST: f32 = 1000.0;

/// One line of the live feed: what was chorded and what it produced.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedLine {
    pub stroke: String,
    pub result: Result<String, String>,
}

#[derive(Default)]
pub struct PracticeState {
    pub feed: Vec<FeedLine>,
    stats: SessionStats,
    started: Option<Instant>,
    last_stroke: String,
}

impl PracticeState {
    pub fn clear(&mut self) {
        self.feed.clear();
        self.stats = SessionStats::new();
        self.started = None;
        self.last_stroke.clear();
    }
}

pub fn handle_events(state: &mut PracticeState, events: &[StenoEvent]) {
    for event in events {
        match event {
            StenoEvent::Stroke(stroke) => {
                state.started.get_or_insert_with(Instant::now);
                state.stats.record_stroke();
                state.last_stroke = stroke.clone();
                state.feed.push(FeedLine {
                    stroke: stroke.clone(),
                    // Filled in by the Text/NoMatch event that follows, if any.
                    result: Ok(String::new()),
                });
                if state.feed.len() > FEED_LEN {
                    state.feed.remove(0);
                }
            }
            StenoEvent::Text(translation) => {
                let text = crate::app::shown(translation);
                state.stats.record_item(&text, true);
                if let Some(last) = state.feed.last_mut() {
                    last.result = Ok(text);
                }
            }
            StenoEvent::NoMatch(stroke) => {
                if let Some(last) = state.feed.last_mut() {
                    last.result = Err(stroke.clone());
                }
            }
            StenoEvent::Undo(_) => {
                if let Some(last) = state.feed.last_mut() {
                    last.result = Ok("(undo)".to_string());
                }
            }
        }
    }
    if let Some(started) = state.started {
        state.stats.set_elapsed_ms(started.elapsed().as_millis() as u64);
    }
}

/// The Practice screen.
///
/// The text takes the height that is left and scrolls inside it, so that the
/// keyboard and the feed below never leave the window.
pub fn page_view(store: Store) -> impl IntoElement {
    // Read once: the theme and the pack change in Settings only, which
    // unmounts this.
    let (t, undo_stroke) = store.peek(|m| (m.theme(), m.pack().undo_stroke.clone()));
    let top = store.select(|m| (m.settings.mode, m.suppression_status()));
    let output = store.select(|m| m.output());
    let written = store.select(|m| {
        (
            m.practice.feed.clone(),
            m.practice.stats.clone(),
            pending_note(m.settings.mode, &m.pending()),
        )
    });

    // nsh keeps lists at their end by itself, but not scroll views. Following
    // the text covers writing, also after scrolling back to read; following
    // the viewport covers resizing and the lines that come and go around it.
    let page = element_ref();
    effect(move || {
        output.get();
        page.scroll_to_end(false);
    });

    view()
        .flex_1()
        .min_h(px(0.0))
        .gap(px(SPACE_SM))
        .child(dynamic(move || {
            let (mode, suppression) = top.get();
            let mut v = view()
                .flex_shrink_0()
                .gap(px(SPACE_SM))
                .child(
                    row()
                        .justify_between()
                        .child(heading(&t, "Practice"))
                        .child(
                            row()
                                .child(undo(store, &t, mode, &undo_stroke))
                                .child(button(&t, "Clear", move || {
                                    store.write(|m| m.clear_output())
                                })),
                        ),
                )
                .child(destination(store, &t, mode));
            if mode == Mode::SystemWide {
                v = v.child(suppression_note(&t, &suppression));
            }
            v
        }))
        .child(space(SPACE_SM))
        .child(
            card(&t)
                .min_h(px(PAGE_MIN))
                .flex_shrink(SHRINKS_FIRST)
                .child(
                    scroll()
                        .test_id("page")
                        .element_ref(&page)
                        .flex_shrink(1.0)
                        .on_layout(move |_: &Bounds<Points>| page.scroll_to_end(false))
                        .child(view().min_h(px(PAGE_REST)).child(dynamic(move || {
                            let output = output.get();
                            if output.is_empty() {
                                muted(&t, "Chord something — what you write appears here.")
                            } else {
                                mono(&output, font::MONO_LG, t.text).test_id("output")
                            }
                        }))),
                ),
        )
        .child(space(SPACE_SM))
        .child(keyboard::live_at_start(store, 0.0, |m| (m.held(), Vec::new())))
        .child(keyboard::legend(&t).flex_shrink_0())
        // The feed sits directly under the keyboard: "what I just pressed"
        // and "what it produced" belong next to each other.
        .child(space(SPACE_SM))
        .child(dynamic(move || {
            let (lines, stats, pending) = written.get();
            row()
                .items_start()
                .gap(px(SPACE_LG))
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .overflow_hidden()
                .child(feed(&t, &lines))
                .child(totals(&t, &stats, &pending))
        }))
}

/// In the other application only the stroke can undo: clicking a button here
/// takes the focus, and the backspaces, away from it.
fn undo(store: Store, t: &Theme, mode: Mode, stroke: &str) -> View {
    match mode {
        Mode::InApp => row().child(button(t, "Undo", move || store.write(|m| m.undo()))),
        Mode::SystemWide if stroke.is_empty() => row(),
        Mode::SystemWide => row().child(muted(t, &format!("undo with {stroke}"))),
    }
}

/// Output destination. This is a consequential switch, so it says where the
/// text will land rather than naming an internal mode.
fn destination(store: Store, t: &Theme, current: Mode) -> View {
    let mut r = row();
    for mode in [Mode::InApp, Mode::SystemWide] {
        r = r.child(selectable(t, current == mode, mode.label(), move || {
            store.write(|m| m.set_mode(mode))
        }));
    }
    r
}

fn suppression_note(t: &Theme, status: &Status) -> Text {
    let (text, colour) = match status {
        Status::NotStarted => ("Starting global capture…".to_string(), t.muted),
        Status::KeysHeld => (
            "Let go of all keys to start — one held down now would get stuck.".to_string(),
            t.mid,
        ),
        Status::Suppressing => (
            "Raw keys are held back — the other app sees only the translation.".to_string(),
            t.ok,
        ),
        Status::Observing(reason) => (
            format!("The letters you press also reach the other app, so undo is off: {reason}."),
            t.mid,
        ),
        Status::Unavailable(reason) => (
            format!("The keys you press are not being captured: {reason}."),
            t.err,
        ),
    };
    small(t, &text, colour)
}

fn feed(t: &Theme, lines: &[FeedLine]) -> View {
    let mut col = view()
        .test_id("feed")
        .min_w(px(200.0))
        .gap(px(2.0))
        .child(muted(t, "recent strokes"))
        .child(space(4.0));
    if lines.is_empty() {
        col = col.child(muted(t, "—"));
    }
    for line in lines.iter().rev().take(6) {
        let result = match &line.result {
            Ok(text) if text.is_empty() => muted(t, "…"),
            Ok(text) => mono(&format!("→ {text}"), font::MONO, t.text),
            Err(_) => mono("→ no match", font::MONO, t.err),
        };
        col = col.child(
            row()
                .child(mono(&line.stroke, font::MONO, t.accent))
                .child(result),
        );
    }
    col
}

/// What settles an unfinished outline. In system-wide mode Space goes to the
/// other application.
fn pending_note(mode: Mode, pending: &[String]) -> String {
    if pending.is_empty() {
        return String::new();
    }
    let settles = match mode {
        Mode::InApp => "press space to settle",
        Mode::SystemWide => "your next stroke settles it",
    };
    format!("waiting on: {} ({settles})", pending.join(" / "))
}

fn totals(t: &Theme, stats: &SessionStats, pending: &str) -> View {
    let wpm = stats
        .wpm()
        .map(|w| format!("{w:.0}"))
        .unwrap_or_else(|| "—".into());
    let mut col = view().gap(px(SPACE_SM)).child(
        row()
            .gap(px(SPACE_LG))
            .items_start()
            .child(stat(t, &wpm, "wpm"))
            .child(stat(t, &stats.strokes().to_string(), "strokes")),
    );
    if !pending.is_empty() {
        col = col.child(muted(t, pending));
    }
    col.child(space(SPACE_MD))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_is_only_offered_where_it_settles_an_outline() {
        let pending = ["KAT".to_string()];
        assert!(pending_note(Mode::InApp, &pending).contains("press space"));
        let elsewhere = pending_note(Mode::SystemWide, &pending);
        assert!(elsewhere.contains("KAT") && !elsewhere.contains("space"), "{elsewhere}");
        assert_eq!(pending_note(Mode::SystemWide, &[]), "");
    }
}
