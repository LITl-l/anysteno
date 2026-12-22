//! The Learn screen: pick a lesson, then drill it.
//!
//! The drill is deliberately forgiving. A wrong answer never advances and never
//! ends the run — it reveals the stroke hint on the keyboard instead, so the
//! learner's next move is always visible. Steno's hard part is recalling a
//! chord, and hiding the answer after a miss just stalls the session.

use std::time::Instant;

use nsh_core::prelude::*;
use steno_core::{Curriculum, Drill, DrillOutcome, SessionStats};

use super::theme::{font, Theme, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use super::{
    button, card, chip, heading, keyboard, label, muted, progress_bar, row, space, stat,
    Store,
};
use crate::app::{Model, StenoEvent};
use crate::state::Settings;

/// Result of the most recent answer, shown until the next one.
#[derive(Debug, Clone, PartialEq)]
enum Feedback {
    Correct,
    Wrong { got: String },
}

#[derive(Default)]
pub struct LearnState {
    drill: Option<Drill>,
    lesson_index: usize,
    stats: SessionStats,
    started: Option<Instant>,
    feedback: Option<Feedback>,
    /// Set when the final item is answered, so the summary can be shown.
    completed: bool,
}

impl LearnState {
    /// Begin `index`, discarding any run in progress.
    pub fn start(&mut self, curriculum: &Curriculum, index: usize) {
        let Some(lesson) = curriculum.get(index) else {
            return;
        };
        self.drill = Some(Drill::new(lesson));
        self.lesson_index = index;
        self.stats = SessionStats::new();
        self.started = None;
        self.feedback = None;
        self.completed = false;
    }

    pub fn stop(&mut self) {
        self.drill = None;
        self.feedback = None;
        self.completed = false;
    }

    /// Skip the current word. Returns `true` if that finished the lesson and
    /// progress was recorded in `settings`.
    pub fn skip(&mut self, pack_code: &str, settings: &mut Settings) -> bool {
        let Some(drill) = self.drill.as_mut() else {
            return false;
        };
        drill.skip();
        self.feedback = None;
        if drill.is_complete() && !self.completed {
            self.completed = true;
            settings.mark_lesson_done(pack_code, self.lesson_index);
            return true;
        }
        false
    }

    pub fn is_drilling(&self) -> bool {
        self.drill.is_some() && !self.completed
    }

    pub fn lesson_index(&self) -> usize {
        self.lesson_index
    }

    /// The chord the learner should be pressing, for the keyboard hint.
    fn target_strokes(&self) -> Vec<String> {
        self.drill
            .as_ref()
            .and_then(|d| d.current())
            .map(|item| item.strokes.clone())
            .unwrap_or_default()
    }

    /// Whether the hint is currently revealed: always on if the user asked for
    /// it, and forced on after a mistake.
    fn hint_visible(&self, settings: &Settings) -> bool {
        settings.show_hints
            || self
                .drill
                .as_ref()
                .is_some_and(|d| d.attempts_on_current() > 0)
    }
}

/// Feed engine output into the drill. Returns `true` if settings changed.
pub fn handle_events(
    state: &mut LearnState,
    events: &[StenoEvent],
    pack_code: &str,
    settings: &mut Settings,
) -> bool {
    let Some(drill) = state.drill.as_mut() else {
        return false;
    };
    let mut settings_changed = false;

    for event in events {
        match event {
            StenoEvent::Stroke(_) => {
                state.started.get_or_insert_with(Instant::now);
                state.stats.record_stroke();
            }
            StenoEvent::Text(translation) => {
                let Some(outcome) = drill.submit(translation) else {
                    continue;
                };
                let text = &crate::app::shown(translation);
                match outcome {
                    DrillOutcome::Correct => {
                        state.stats.record_item(text, true);
                        state.feedback = Some(Feedback::Correct);
                    }
                    DrillOutcome::Wrong => {
                        state.stats.record_item(text, false);
                        state.feedback = Some(Feedback::Wrong { got: text.clone() });
                    }
                }
                if drill.is_complete() && !state.completed {
                    state.completed = true;
                    settings.mark_lesson_done(pack_code, state.lesson_index);
                    settings_changed = true;
                }
            }
            // An unmatched chord is a wrong answer the dictionary couldn't even
            // name. Show what was chorded so the learner can see the miss.
            StenoEvent::NoMatch(stroke) => {
                state.stats.record_item("", false);
                state.feedback = Some(Feedback::Wrong {
                    got: format!("{stroke} (no match)"),
                });
            }
            StenoEvent::Undo => state.feedback = None,
        }
    }

    if let Some(started) = state.started {
        state.stats.set_elapsed_ms(started.elapsed().as_millis() as u64);
    }
    settings_changed
}

// --- view models -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct LessonRow {
    index: usize,
    title: String,
    subtitle: String,
    done: bool,
    next: bool,
    review: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct DrillPage {
    title: String,
    position: usize,
    total: usize,
    attempts: usize,
    current: String,
    targets: Vec<String>,
    hint_visible: bool,
    feedback: Option<Feedback>,
    stats: SessionStats,
}

#[derive(Debug, Clone, PartialEq)]
enum Page {
    Empty { pack: String, entries: usize },
    List { pack: String, done: usize, lessons: Vec<LessonRow> },
    Drill(DrillPage),
    Summary { done: usize, total: usize, stats: SessionStats, has_next: bool },
}

fn page(m: &Model) -> Page {
    let curriculum = &m.curriculum;
    let pack = m.pack();
    let state = &m.learn;
    if curriculum.is_empty() {
        return Page::Empty {
            pack: pack.name.clone(),
            entries: pack.dict.len(),
        };
    }
    if state.completed {
        return Page::Summary {
            done: m.settings.lessons_done(&m.settings.pack_code).min(curriculum.len()),
            total: curriculum.len(),
            stats: state.stats.clone(),
            has_next: state.lesson_index + 1 < curriculum.len(),
        };
    }
    if let Some(drill) = &state.drill {
        return Page::Drill(DrillPage {
            title: curriculum
                .get(state.lesson_index)
                .map(|l| l.title())
                .unwrap_or_default(),
            position: drill.position(),
            total: drill.total(),
            attempts: drill.attempts_on_current(),
            current: drill.current().map(|i| i.text.clone()).unwrap_or_default(),
            targets: state.target_strokes(),
            hint_visible: state.hint_visible(&m.settings),
            feedback: state.feedback.clone(),
            stats: state.stats.clone(),
        });
    }
    let done = m.settings.lessons_done(&pack.code);
    let next = done.min(curriculum.len().saturating_sub(1));
    Page::List {
        pack: pack.name.clone(),
        done,
        lessons: curriculum
            .lessons()
            .iter()
            .map(|lesson| {
                let is_done = lesson.index < done;
                LessonRow {
                    index: lesson.index,
                    title: lesson.title(),
                    subtitle: if lesson.is_review() {
                        format!("{} words to consolidate", lesson.len())
                    } else {
                        format!("new keys {} · {} words", lesson.keys_label(), lesson.len())
                    },
                    done: is_done,
                    next: lesson.index == next && !is_done,
                    review: lesson.is_review(),
                }
            })
            .collect(),
    }
}

// --- views ---------------------------------------------------------------------

/// The Learn screen.
pub fn page_view(store: Store) -> impl IntoElement {
    let page = store.select(|m| (m.theme(), page(m)));
    view().flex_1().child(dynamic(move || {
        let (t, p) = page.get();
        match p {
            Page::Empty { pack, entries } => empty_state(&t, &pack, entries),
            Page::List {
                pack,
                done,
                lessons,
            } => lesson_list(store, &t, &pack, done, lessons),
            Page::Drill(d) => drill_view(store, &t, d),
            Page::Summary {
                done,
                total,
                stats,
                has_next,
            } => summary(store, &t, done, total, &stats, has_next),
        }
    }))
}

fn lesson_list(store: Store, t: &Theme, pack: &str, done: usize, lessons: Vec<LessonRow>) -> View {
    let total = lessons.len();
    let mut list = view().gap(px(SPACE_SM));
    for lesson in lessons {
        let mut title = row().child(label(&lesson.title, font::BODY, t.text).font_weight(FontWeight::BOLD));
        if lesson.done {
            title = title.child(chip(t, "done", t.ok));
        }
        if lesson.next {
            title = title.child(chip(t, "next up", t.accent));
        }
        if lesson.review {
            title = title.child(chip(t, "review", t.mid));
        }
        let index = lesson.index;
        let action = if lesson.done { "Practise again" } else { "Start" };
        list = list.child(
            card(t).child(
                row()
                    .justify_between()
                    .child(view().flex_1().gap(px(2.0)).child(title).child(muted(t, &lesson.subtitle)))
                    .child(
                        button(t, action, move || store.write(|m| m.start_lesson(index)))
                            .test_id(&format!("start-lesson-{index}")),
                    ),
            ),
        );
    }

    view()
        .flex_1()
        .child(heading(t, &format!("{pack} — lessons")))
        .child(muted(
            t,
            &format!(
                "{} of {} finished. Lessons are generated from this pack's layout and dictionary.",
                done.min(total),
                total
            ),
        ))
        .child(space(SPACE_SM))
        .child(progress_bar(t, done as f32 / total as f32, t.accent))
        .child(space(SPACE_MD))
        .child(scroll().flex_1().child(list))
}

fn drill_view(store: Store, t: &Theme, d: DrillPage) -> View {
    let mut prompt = view()
        .items_center()
        .child(muted(t, &format!("word {} of {}", d.position + 1, d.total)))
        .child(space(SPACE_XS))
        .child(label(&d.current, font::DISPLAY, t.text).test_id("prompt"))
        .child(space(SPACE_SM));
    if d.hint_visible {
        let layout = store.peek(|m| m.pack().layout.clone());
        for stroke in &d.targets {
            prompt = prompt.child(keyboard::stroke_label(t, &layout, stroke));
        }
        if d.targets.len() > 1 {
            prompt = prompt.child(muted(t, "two strokes, one after the other"));
        }
    } else {
        prompt = prompt.child(muted(t, "chord it — a hint appears if you miss"));
    }

    // The keyboard only hints the *first* stroke: highlighting a two-stroke
    // word's keys at once would show a chord that must never be pressed
    // together.
    let first = if d.hint_visible {
        d.targets.first().cloned()
    } else {
        None
    };
    let board = keyboard::live(store, 0.0, move |m| {
        let ids = first
            .as_ref()
            .and_then(|s| steno_core::parse_stroke(m.pack().layout.order(), s))
            .unwrap_or_default();
        (m.held(), ids)
    });

    // Feedback, centred under the prompt it refers to. Worded rather than
    // symbolic, so it reads the same whatever fonts the system has.
    let mut feedback = view().items_center();
    feedback = match &d.feedback {
        Some(Feedback::Correct) => feedback.child(label("Correct", font::BODY, t.ok)),
        Some(Feedback::Wrong { got }) => feedback.child(label(
            &format!("Not quite — that gave “{got}”"),
            font::BODY,
            t.err,
        )),
        None => feedback.child(muted(t, "chord the word above")),
    };
    if d.attempts > 0 {
        let plural = if d.attempts == 1 { "try" } else { "tries" };
        feedback = feedback.child(muted(t, &format!("{} {plural} on this word", d.attempts)));
    }

    view()
        .flex_1()
        .child(
            row()
                .justify_between()
                .child(heading(t, &d.title))
                .child(
                    row()
                        .child(button(t, "Skip word", move || store.write(|m| m.skip_word())))
                        .child(button(t, "End lesson", move || store.write(|m| m.end_lesson()))),
                ),
        )
        .child(space(SPACE_SM))
        .child(progress_bar(t, d.position as f32 / d.total.max(1) as f32, t.ok))
        .child(space(SPACE_LG))
        .child(prompt)
        .child(space(SPACE_MD))
        .child(board)
        .child(space(SPACE_SM))
        .child(feedback)
        // The score sits at the bottom of the panel rather than directly under
        // the keyboard, so the drill doesn't float in a half-empty window.
        .child(view().flex_1())
        .child(
            row()
                .gap(px(SPACE_LG))
                .items_start()
                .child(stat(t, &fmt_wpm(&d.stats), "wpm"))
                .child(stat(t, &fmt_accuracy(&d.stats), "accuracy"))
                .child(stat(t, &format!("{}/{}", d.position, d.total), "words")),
        )
}

fn summary(
    store: Store,
    t: &Theme,
    done: usize,
    total: usize,
    stats: &SessionStats,
    has_next: bool,
) -> View {
    let mut actions = row();
    if has_next {
        actions = actions.child(button(t, "Next lesson", move || {
            store.write(|m| {
                let next = m.learn.lesson_index() + 1;
                m.start_lesson(next)
            })
        }));
    }
    actions = actions
        .child(button(t, "Repeat", move || {
            store.write(|m| {
                let index = m.learn.lesson_index();
                m.start_lesson(index)
            })
        }))
        .child(button(t, "All lessons", move || store.write(|m| m.end_lesson())));

    // Sit the summary a little above centre rather than pinned to the top of
    // an otherwise empty panel.
    view()
        .flex_1()
        .items_center()
        .child(view().flex_grow(0.22))
        .child(label("Lesson complete", font::DISPLAY, t.ok))
        .child(space(SPACE_SM))
        .child(muted(t, &format!("{done} of {total} lessons finished")))
        .child(space(SPACE_LG))
        .child(
            card(t).child(
                row()
                    .justify_between()
                    .child(
                        row()
                            .gap(px(SPACE_LG))
                            .items_start()
                            .child(stat(t, &fmt_wpm(stats), "wpm"))
                            .child(stat(t, &fmt_accuracy(stats), "accuracy"))
                            .child(stat(t, &stats.strokes().to_string(), "strokes")),
                    )
                    .child(actions),
            ),
        )
        .child(view().flex_grow(1.0))
}

fn empty_state(t: &Theme, pack: &str, entries: usize) -> View {
    view()
        .items_center()
        .child(space(SPACE_LG))
        .child(heading(t, "No lessons for this pack"))
        .child(space(SPACE_SM))
        .child(muted(
            t,
            &format!(
                "“{pack}” has {entries} dictionary entries that this layout can chord. Add entries \
                 to its dict.json or user.json and restart to generate lessons."
            ),
        ))
}

fn fmt_wpm(stats: &SessionStats) -> String {
    stats
        .wpm()
        .map(|w| format!("{w:.0}"))
        .unwrap_or_else(|| "—".to_string())
}

fn fmt_accuracy(stats: &SessionStats) -> String {
    stats
        .accuracy()
        .map(|a| format!("{:.0}%", a * 100.0))
        .unwrap_or_else(|| "—".to_string())
}
