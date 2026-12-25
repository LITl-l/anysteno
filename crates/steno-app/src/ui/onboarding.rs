//! First run. Steno's one counter-intuitive idea is that you press several keys
//! *together* and the word appears when you let go — someone who types normally
//! will hold nothing and see nothing. This screen exists to say that once, with
//! the keyboard right there, before handing over to the first lesson.

use nsh_core::prelude::*;
use steno_core::{Curriculum, LessonItem, Pack};

use super::theme::{font, Theme, SPACE_MD, SPACE_SM};
use super::{body, button, card, heading, keyboard, label, muted, row, small, space, Store};
use crate::app::StenoEvent;

/// What the last chord wrote, or the stroke that matched nothing.
#[derive(Default)]
pub struct WalkthroughState {
    answer: Option<Result<String, String>>,
}

pub fn handle_events(state: &mut WalkthroughState, events: &[StenoEvent]) {
    for event in events {
        match event {
            StenoEvent::Stroke(_) => {}
            StenoEvent::Text(translation) => {
                state.answer = Some(Ok(crate::app::shown(translation)));
            }
            StenoEvent::NoMatch(stroke) => state.answer = Some(Err(stroke.clone())),
            StenoEvent::Undo(_) => state.answer = None,
        }
    }
}

/// Pick something to demonstrate with.
///
/// It must be a *chord*, and preferably a real word. The earliest lesson items
/// are single keys, so demonstrating "hold these keys at once" with the first
/// one available would teach nothing; and a fingerspelled letter, while
/// technically a chord, doesn't show why anyone would bother. A letter that
/// sits on two keys (`S`) would outline both, and "hold the outlined keys"
/// would then ask for one finger too many. Each preference
/// falls back to the next, so an unusual pack still gets something to show.
fn example(pack: &Pack, curriculum: &Curriculum) -> Option<LessonItem> {
    let order = pack.layout.order();
    let items = || curriculum.lessons().iter().flat_map(|l| l.items.iter());
    let is_chord = |item: &LessonItem| {
        item.strokes.len() == 1
            && item
                .strokes
                .first()
                .and_then(|s| steno_core::parse_stroke(order, s))
                .is_some_and(|ids| ids.len() >= 2)
    };
    let is_word = |item: &LessonItem| item.text.chars().count() > 1;
    let is_exact = |item: &LessonItem| {
        item.strokes
            .iter()
            .filter_map(|s| steno_core::parse_stroke(order, s))
            .flatten()
            .all(|id| pack.layout.physical_keys_for(&id).len() == 1)
    };

    items()
        .find(|item| is_chord(item) && is_word(item) && is_exact(item))
        .or_else(|| items().find(|item| is_chord(item) && is_exact(item)))
        .or_else(|| items().find(|item| is_chord(item) && is_word(item)))
        .or_else(|| items().find(|item| is_chord(item)))
        .or_else(|| items().next())
        .cloned()
}

/// What the walkthrough shows, apart from the live keyboard.
#[derive(Clone, PartialEq)]
struct Onboarding {
    theme: Theme,
    demo: Option<LessonItem>,
    undo_stroke: String,
}

/// The word a chord wrote. The line is there from the start, so that nothing
/// moves under the learner's eyes when the word appears.
fn answer(store: Store, t: &Theme) -> View {
    let t = *t;
    let answer = store.select(|m| m.walkthrough.answer.clone());
    row().min_h(px(26.0)).child(dynamic(move || match answer.get() {
        None => muted(&t, "Your word appears here."),
        Some(Ok(text)) => label(&text, font::HEADING, t.accent),
        Some(Err(stroke)) => small(
            &t,
            &format!("“{stroke}” writes nothing — hold all the outlined keys, then release."),
            t.err,
        ),
    }))
}

/// The walkthrough. Its button dismisses it for good.
pub fn page_view(store: Store) -> impl IntoElement {
    let page = store.select(|m| Onboarding {
        theme: m.theme(),
        demo: example(m.pack(), &m.curriculum),
        undo_stroke: m.pack().undo_stroke.clone(),
    });
    scroll().flex_1().child(dynamic(move || {
        let p = page.get();
        let t = p.theme;
        let mut col = view()
            .gap(px(SPACE_MD))
            .child(
                view()
                    .items_center()
                    .child(label("Welcome to anysteno", font::DISPLAY, t.text))
                    .child(muted(
                        &t,
                        "Stenography on the keyboard you already own — no machine required.",
                    )),
            )
            .child(
                card(&t)
                    .child(heading(&t, "Press keys together, not one at a time"))
                    .child(body(
                        &t,
                        "A whole word is one chord. Hold all of its keys down at once and let go — \
                         the word appears when the last key comes up. Staggered presses still count \
                         as one chord, so you don't have to be precise.",
                    )),
            );

        if let Some(item) = p.demo.clone() {
            let ids_item = item.clone();
            col = col.child(
                card(&t)
                    .child(
                        row()
                            .child(heading(&t, "Try it:"))
                            .child(label(&item.text, font::HEADING, t.accent))
                            .child(muted(&t, "— hold the outlined keys, then release")),
                    )
                    .child(keyboard::live_at_start(store, 2.0 * SPACE_MD + 2.0, move |m| {
                        let ids = ids_item
                            .strokes
                            .first()
                            .and_then(|s| steno_core::parse_stroke(m.pack().layout.order(), s))
                            .unwrap_or_default();
                        (m.held(), ids)
                    }))
                    .child(keyboard::legend(&t))
                    .child(answer(store, &t)),
            );
        }

        let mut tips = card(&t);
        for line in [
            format!(
                "The “{}” chord undoes the last word — it's your backspace.",
                p.undo_stroke
            ),
            "Learn drills you word by word. Practice is a free page to write on.".to_string(),
        ] {
            tips = tips.child(body(&t, &format!("· {line}")));
        }
        col = col.child(tips);

        col.child(
            view().items_center().child(button(&t, "Start the first lesson", move || {
                store.write(|m| m.finish_onboarding())
            })),
        )
        .child(space(SPACE_SM))
    }))
}
