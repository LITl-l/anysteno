//! The Learn screen: pick a lesson, then drill it.
//!
//! The drill is deliberately forgiving. A wrong answer never advances and never
//! ends the run — it reveals the stroke hint on the keyboard instead, so the
//! learner's next move is always visible. Steno's hard part is recalling a
//! chord, and hiding the answer after a miss just stalls the session.

use std::time::Instant;

use nsh_core::prelude::*;
use steno_core::{
    Answer, Curriculum, Drill, DrillOutcome, Pack, ReverseIndex, SessionStats, Translation,
};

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
    /// Set when the final item is answered or skipped, so the summary can be
    /// shown.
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

    /// Skip the current word. Returns `true` if progress was recorded in
    /// `settings`.
    pub fn skip(&mut self, pack_code: &str, settings: &mut Settings) -> bool {
        let Some(drill) = self.drill.as_mut() else {
            return false;
        };
        drill.skip();
        self.feedback = None;
        drill.is_complete() && self.complete(pack_code, settings)
    }

    /// Show the summary, and record the lesson unless no word was answered
    /// correctly: "done" would then only say that the learner had seen it.
    /// Returns `true` if progress was recorded.
    fn complete(&mut self, pack_code: &str, settings: &mut Settings) -> bool {
        let first_time = !std::mem::replace(&mut self.completed, true);
        let counts = first_time && self.stats.correct() > 0;
        if counts {
            settings.mark_lesson_done(pack_code, self.lesson_index);
        }
        counts
    }

    /// Judge a word that was left half written, as Space asks for.
    pub fn settle(&mut self, pack: &Pack) {
        if let Some(answer) = self.drill.as_mut().and_then(|d| d.settle(&pack.dict)) {
            self.record(answer);
        }
    }

    /// Forget the strokes of a word that needs more of them, without judging it.
    pub fn abandon_word(&mut self) {
        if let Some(drill) = self.drill.as_mut() {
            drill.abandon_word();
        }
    }

    fn record(&mut self, answer: Answer) {
        let wrote: Vec<String> = answer
            .wrote
            .iter()
            .map(|t| match t {
                Translation::Text { text, .. } => crate::app::shown(text),
                // Show what was chorded so the learner can see the miss.
                Translation::NoMatch { stroke } => format!("{stroke} (no match)"),
            })
            .collect();
        let wrote = wrote.join(" ");
        let correct = answer.outcome == DrillOutcome::Correct;
        self.stats.record_item(&wrote, correct);
        self.feedback = Some(if correct {
            Feedback::Correct
        } else {
            Feedback::Wrong { got: wrote }
        });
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
    pack: &Pack,
    index: &ReverseIndex,
    settings: &mut Settings,
) -> bool {
    let mut settings_changed = false;

    for event in events {
        let Some(drill) = state.drill.as_mut() else {
            return false;
        };
        match event {
            StenoEvent::Stroke(stroke) => {
                state.started.get_or_insert_with(Instant::now);
                state.stats.record_stroke();
                if *stroke == pack.undo_stroke {
                    continue; // the `Undo` that follows deals with it
                }
                let answer = drill.stroke(&pack.dict, index, stroke);
                let complete = drill.is_complete();
                match answer {
                    Some(answer) => state.record(answer),
                    None => state.feedback = None,
                }
                if complete {
                    settings_changed |= state.complete(&pack.code, settings);
                }
            }
            // What the engine made of the strokes, which the drill has already
            // judged one by one.
            StenoEvent::Text(_) | StenoEvent::NoMatch(_) => {}
            // The strokes that wait here are the drill's own, not the engine's.
            StenoEvent::Undo(_) => {
                drill.take_back();
                state.feedback = None;
            }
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
    waiting: Vec<String>,
    hint_visible: bool,
    feedback: Option<Feedback>,
    stats: SessionStats,
}

#[derive(Debug, Clone, PartialEq)]
struct SummaryPage {
    /// Lessons finished, of `total`.
    done: usize,
    total: usize,
    /// Whether this lesson is one of them, from this run or an earlier one.
    finished: bool,
    has_next: bool,
    stats: SessionStats,
}

#[derive(Debug, Clone, PartialEq)]
enum Page {
    Empty { pack: String, entries: usize },
    List { pack: String, done: usize, lessons: Vec<LessonRow> },
    Drill(DrillPage),
    Summary(SummaryPage),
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
        let done = m.settings.lessons_done(&pack.code);
        let finished = state.lesson_index < done;
        return Page::Summary(SummaryPage {
            done: done.min(curriculum.len()),
            total: curriculum.len(),
            finished,
            // Progress is a count, so finishing the next lesson would mark this
            // one as finished after all.
            has_next: finished && state.lesson_index + 1 < curriculum.len(),
            stats: state.stats.clone(),
        });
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
            waiting: drill.waiting().to_vec(),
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
                        format!("{} to consolidate", words(lesson.len()))
                    } else {
                        format!("new keys {} · {}", lesson.keys_label(), words(lesson.len()))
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
            Page::Summary(s) => summary(store, &t, s),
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
            prompt = prompt.child(muted(
                t,
                &format!("{} strokes, one after the other", d.targets.len()),
            ));
        }
    } else {
        prompt = prompt.child(muted(t, "chord it — a hint appears if you miss"));
    }

    // The keyboard only hints the *next* stroke: highlighting a two-stroke
    // word's keys at once would show a chord that must never be pressed
    // together.
    let played = if d.targets.starts_with(&d.waiting) {
        d.waiting.len()
    } else {
        0 // another spelling than the hint's, so the hint starts over
    };
    let next = if d.hint_visible {
        d.targets.get(played).cloned()
    } else {
        None
    };
    let board = keyboard::live(store, 0.0, move |m| {
        let ids = next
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
        None if d.waiting.is_empty() => feedback.child(muted(t, "chord the word above")),
        None => feedback,
    };
    if !d.waiting.is_empty() {
        feedback = feedback.child(label(
            &format!("{} so far — the word takes another stroke", d.waiting.join("/")),
            font::BODY,
            t.mid,
        ));
    }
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

fn summary(store: Store, t: &Theme, s: SummaryPage) -> View {
    let mut actions = row();
    if s.has_next {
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

    let answered = s.stats.correct() > 0;
    let mut headline = view().items_center().gap(px(SPACE_SM));
    headline = if answered {
        headline.child(label("Lesson complete", font::DISPLAY, t.ok))
    } else {
        let standing = if s.finished {
            "This lesson still counts as finished from before."
        } else {
            "This lesson does not count as finished yet. One right answer is enough."
        };
        headline
            .child(label("No word answered correctly", font::DISPLAY, t.mid))
            .child(label(standing, font::BODY, t.text))
    };

    // Sit the summary a little above centre rather than pinned to the top of
    // an otherwise empty panel.
    view()
        .flex_1()
        .items_center()
        .child(view().flex_grow(0.22))
        .child(headline)
        .child(space(SPACE_SM))
        .child(muted(t, &format!("{} of {} lessons finished", s.done, s.total)))
        .child(space(SPACE_LG))
        .child(
            card(t).child(
                row()
                    .justify_between()
                    .child(
                        row()
                            .gap(px(SPACE_LG))
                            .items_start()
                            .child(stat(t, &fmt_wpm(&s.stats), "wpm"))
                            .child(stat(t, &fmt_accuracy(&s.stats), "accuracy"))
                            .child(stat(t, &s.stats.strokes().to_string(), "strokes")),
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
                "“{pack}” has {entries} dictionary entries, and none that can be drilled. Add entries \
                 to its dict.json or user.json and restart to generate lessons."
            ),
        ))
}

fn words(n: usize) -> String {
    match n {
        1 => "1 word".to_string(),
        n => format!("{n} words"),
    }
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
